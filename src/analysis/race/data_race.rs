//! Shared-data races by lockset. Each place a routine is started to run
//! concurrently — a thread, work item, timer or interrupt handler — gives
//! two sides that run at the same time:
//!
//! - the routine and everything it calls, and
//! - the code that started it, from the start until it waits for the
//!   routine (`pthread_join`, `kthread_stop`, …) — and, if it never waits
//!   there, its callers' code after the call to it.
//!
//! A variable accessed on both sides, written on at least one, with no lock
//! held in common at the two places, is a race. A routine started in a loop
//! (and not waited for inside that loop) races with itself; two routines
//! started from different code, or overlapping in the same code, race with
//! each other. Writes made before a routine starts don't race with it.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use super::facts::{Access, LockSet};
use super::names;
use super::program::{Entry, Program};
use super::{Located, Vars};
use crate::analysis::Severity;

const RULE: &str = "data-race";
const CWE: u32 = 362;

/// A place a routine is started.
struct Spawn {
    /// The function starting it, and the line.
    site: usize,
    line: u32,
    /// The first line after it where the starter waits for routines, or
    /// `u32::MAX`.
    until: u32,
    /// Started in a loop and not waited for in that loop: many instances.
    many: bool,
    /// The routine.
    entry: usize,
}

/// One side of a spawn: the accesses it makes, by variable, one per
/// distinct (write, locks held).
struct Side<'f> {
    spawn: usize,
    /// The routine's side (else the starter's).
    routine: bool,
    accesses: BTreeMap<&'f str, Vec<Seen<'f>>>,
}

struct Seen<'f> {
    function: usize,
    access: &'f Access,
    locks: LockSet,
}

/// Two accesses that race.
struct Conflict<'s, 'f> {
    reported: &'s Seen<'f>,
    reported_side: &'s Side<'f>,
    other: &'s Seen<'f>,
    other_side: &'s Side<'f>,
    both_write: bool,
}

/// Data-race findings across the project.
pub(super) fn check(program: &Program, vars: &Vars, out: &mut Vec<Located>) {
    let spawns = spawns(program);
    if spawns.is_empty() {
        return;
    }
    let callers = program.callers();
    let routines: Vec<Side> = spawns
        .iter()
        .enumerate()
        .map(|(index, spawn)| {
            let reached = program.reach(&[(spawn.entry, Entry::whole())]);
            side(program, index, true, &reached)
        })
        .collect();
    let starters: Vec<Side> = spawns
        .iter()
        .enumerate()
        .map(|(index, spawn)| {
            let reached = program.reach(&continuation(program, &callers, spawn));
            side(program, index, false, &reached)
        })
        .collect();
    let keys: BTreeSet<&str> = routines
        .iter()
        .flat_map(|side| side.accesses.keys().copied())
        .collect();
    for key in keys {
        let mut best = None;
        for (i, routine) in routines.iter().enumerate() {
            consider(&mut best, key, routine, &starters[i]);
            if spawns[i].many {
                consider(&mut best, key, routine, routine);
            }
            for (j, other) in routines.iter().enumerate().skip(i + 1) {
                if overlap(&spawns[i], &spawns[j]) {
                    consider(&mut best, key, routine, other);
                }
            }
        }
        if let Some(conflict) = best {
            out.push(report(program, vars, &spawns, key, &conflict));
        }
    }
}

/// Every place a project routine is started concurrently.
fn spawns(program: &Program) -> Vec<Spawn> {
    let mut spawns = Vec::new();
    for (site, facts) in program.facts.iter().enumerate() {
        for call in &facts.calls {
            let Some(positions) = names::thread_start(&call.callee) else {
                continue;
            };
            let wait = facts
                .calls
                .iter()
                .filter(|c| c.line > call.line && names::waits_for_routine(&c.callee))
                .min_by_key(|c| c.line);
            let waited_in_loop =
                wait.is_some_and(|c| c.loop_id.is_some() && c.loop_id == call.loop_id);
            let mut entries: Vec<usize> = positions
                .iter()
                .filter_map(|&position| call.args.get(position))
                .filter_map(|arg| program.routine(&facts.file, arg))
                .collect();
            entries.dedup();
            for entry in entries {
                spawns.push(Spawn {
                    site,
                    line: call.line,
                    until: wait.map_or(u32::MAX, |c| c.line),
                    many: call.loop_id.is_some() && !waited_in_loop,
                    entry,
                });
            }
        }
    }
    spawns
}

/// The starter's side of a spawn: its own code from the start until it
/// waits, and — if it doesn't wait — each caller's code after calling it.
fn continuation(
    program: &Program,
    callers: &HashMap<usize, Vec<(usize, u32)>>,
    spawn: &Spawn,
) -> Vec<(usize, Entry)> {
    let mut roots = vec![(spawn.site, Entry::window(spawn.line, spawn.until))];
    if spawn.until != u32::MAX {
        return roots;
    }
    let mut seen = HashSet::from([spawn.site]);
    let mut work = vec![spawn.site];
    while let Some(function) = work.pop() {
        for &(caller, line) in callers.get(&function).into_iter().flatten() {
            if !seen.insert(caller) {
                continue;
            }
            let until = first_wait_after(program, caller, line);
            roots.push((caller, Entry::window(line, until)));
            if until == u32::MAX {
                work.push(caller);
            }
        }
    }
    roots
}

fn first_wait_after(program: &Program, function: usize, line: u32) -> u32 {
    program.facts[function]
        .calls
        .iter()
        .filter(|call| call.line > line && names::waits_for_routine(&call.callee))
        .map(|call| call.line)
        .min()
        .unwrap_or(u32::MAX)
}

/// Whether two spawns' routines can run at the same time: started from
/// different code, or from the same code with overlapping lifetimes.
fn overlap(a: &Spawn, b: &Spawn) -> bool {
    a.site != b.site || (a.line < b.until && b.line < a.until)
}

/// The accesses made on one side, with the locks held at each.
fn side<'f>(
    program: &Program<'f>,
    spawn: usize,
    routine: bool,
    reached: &BTreeMap<usize, Entry>,
) -> Side<'f> {
    let mut accesses: BTreeMap<&str, Vec<Seen>> = BTreeMap::new();
    for (&function, entry) in reached {
        let facts = &program.facts[function];
        for access in facts.accesses.iter().filter(|a| entry.covers(a.line)) {
            let locks: LockSet = entry.locks.union(&access.held).cloned().collect();
            let seen = accesses.entry(access.key.as_str()).or_default();
            if !seen
                .iter()
                .any(|s| s.access.write == access.write && s.locks == locks)
            {
                seen.push(Seen {
                    function,
                    access,
                    locks,
                });
            }
        }
    }
    Side {
        spawn,
        routine,
        accesses,
    }
}

/// Keep the first conflict on `key` between two sides, preferring two
/// writes over a write and a read.
fn consider<'s, 'f>(
    best: &mut Option<Conflict<'s, 'f>>,
    key: &str,
    x: &'s Side<'f>,
    y: &'s Side<'f>,
) {
    let (Some(xs), Some(ys)) = (x.accesses.get(key), y.accesses.get(key)) else {
        return;
    };
    if best.as_ref().is_some_and(|b| b.both_write) {
        return;
    }
    for a in xs {
        for b in ys {
            let (aw, bw) = (a.access.write, b.access.write);
            if !(aw || bw) || !a.locks.is_disjoint(&b.locks) {
                continue;
            }
            let conflict = if aw {
                Conflict {
                    reported: a,
                    reported_side: x,
                    other: b,
                    other_side: y,
                    both_write: bw,
                }
            } else {
                Conflict {
                    reported: b,
                    reported_side: y,
                    other: a,
                    other_side: x,
                    both_write: false,
                }
            };
            let better = match best {
                None => true,
                Some(current) => conflict.both_write && !current.both_write,
            };
            if better {
                *best = Some(conflict);
            }
        }
    }
}

fn report(program: &Program, vars: &Vars, spawns: &[Spawn], key: &str, c: &Conflict) -> Located {
    let name = vars.name(key);
    let other_place = program.place(c.other.function, c.other.access.line);
    let verb = |seen: &Seen| if seen.access.write { "written" } else { "read" };
    let same_side = std::ptr::eq(c.reported_side, c.other_side);
    let message = if same_side {
        let spawn = &spawns[c.reported_side.spawn];
        let routine = &program.facts[spawn.entry].name;
        let started = program.place(spawn.site, spawn.line);
        if std::ptr::eq(c.reported, c.other) {
            format!(
                "`{name}` is written here by every `{routine}` started in the loop at \
                 {started}, with no lock held — the instances race with each other."
            )
        } else {
            format!(
                "`{name}` is {} here and {} at {other_place} by the `{routine}` instances \
                 started in the loop at {started}, and no lock is held at both places.",
                verb(c.reported),
                verb(c.other),
            )
        }
    } else {
        format!(
            "`{name}` is {} here by {}, and {} at {other_place} by {}, and no lock is held at \
             both places.",
            verb(c.reported),
            who(program, spawns, c.reported_side),
            verb(c.other),
            who(program, spawns, c.other_side),
        )
    };
    Located {
        file: program.facts[c.reported.function].file.clone(),
        line: c.reported.access.line,
        columns: c.reported.access.columns,
        rule: RULE,
        cwe: CWE,
        severity: if c.both_write {
            Severity::High
        } else {
            Severity::Medium
        },
        message,
    }
}

/// Who runs one side, for a message.
fn who(program: &Program, spawns: &[Spawn], side: &Side) -> String {
    let spawn = &spawns[side.spawn];
    let routine = &program.facts[spawn.entry].name;
    let started = program.place(spawn.site, spawn.line);
    if side.routine {
        format!("`{routine}` (started at {started})")
    } else {
        format!("the code that starts `{routine}` (at {started})")
    }
}
