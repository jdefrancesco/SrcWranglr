//! Lock misuse: what each function's walk found (a lock left held on a
//! return other paths unlock on, taken twice, released twice), plus lock
//! order inversion across the project — one function takes `b` while
//! holding `a`, another `a` while holding `b`, so two threads running both
//! can each hold one lock and wait forever for the other (CWE-833).

use std::collections::BTreeMap;

use super::facts::{FnFacts, Misuse, MisuseKind};
use super::program::Program;
use super::Located;
use crate::analysis::Severity;

/// Lock-misuse findings across the project.
pub(super) fn check(program: &Program, out: &mut Vec<Located>) {
    for facts in program.facts {
        out.extend(facts.misuse.iter().map(|misuse| located(facts, misuse)));
    }
    inversions(program, out);
}

fn located(facts: &FnFacts, misuse: &Misuse) -> Located {
    let (rule, cwe, message) = described(misuse);
    Located {
        file: facts.file.clone(),
        line: misuse.line,
        columns: None,
        rule,
        cwe,
        severity: Severity::Medium,
        message,
    }
}

/// A misuse's rule, CWE and message.
fn described(misuse: &Misuse) -> (&'static str, u32, String) {
    let lock = &misuse.lock;
    let earlier = misuse.earlier;
    match misuse.kind {
        MisuseKind::NotReleased => {
            let place = if misuse.at_end {
                "where the function ends"
            } else {
                "when this path returns"
            };
            (
                "lock-not-released",
                667,
                format!(
                    "`{lock}` is still locked {place} (it was locked at line {earlier}), while \
                     the function's other paths return with it unlocked."
                ),
            )
        }
        MisuseKind::NotRelocked => (
            "lock-not-reacquired",
            667,
            format!(
                "`{lock}` is left unlocked when this path returns: it was unlocked at line \
                 {earlier} and, unlike the function's other paths, not locked again — callers \
                 expect it still held."
            ),
        ),
        MisuseKind::DoubleLock => (
            "double-lock",
            764,
            format!(
                "`{lock}` is locked again here while still held from line {earlier}; a \
                 non-recursive lock deadlocks."
            ),
        ),
        MisuseKind::DoubleUnlock => (
            "double-unlock",
            765,
            format!(
                "`{lock}` is unlocked again here; this path already unlocked it at line {earlier}."
            ),
        ),
    }
}

/// A place taking one order and a place taking the other, in different
/// functions. Both orders in one function only is the address-ordering
/// idiom (`if (a < b) lock a, b; else lock b, a;`): different objects.
fn in_different_functions(
    forward: &BTreeMap<usize, u32>,
    backward: &BTreeMap<usize, u32>,
) -> Option<((usize, u32), (usize, u32))> {
    forward.iter().find_map(|(&fa, &la)| {
        let (&fb, &lb) = backward.iter().find(|(&fb, _)| fb != fa)?;
        Some(((fa, la), (fb, lb)))
    })
}

/// One finding per pair of locks taken in both orders, at the later of the
/// two places (by file and line).
fn inversions(program: &Program, out: &mut Vec<Located>) {
    // Each order's first place in each function that takes it.
    let mut seen: BTreeMap<(&str, &str), BTreeMap<usize, u32>> = BTreeMap::new();
    for (index, facts) in program.facts.iter().enumerate() {
        for order in &facts.orders {
            seen.entry((order.first.as_str(), order.then.as_str()))
                .or_default()
                .entry(index)
                .or_insert(order.line);
        }
    }
    for (&(a, b), forward) in &seen {
        if a >= b {
            continue;
        }
        let Some(backward) = seen.get(&(b, a)) else {
            continue;
        };
        let Some(((fa, la), (fb, lb))) = in_different_functions(forward, backward) else {
            continue;
        };
        let place_ab = (&program.facts[fa].file, la);
        let place_ba = (&program.facts[fb].file, lb);
        // Report where the later order is taken; describe the other.
        let ((at, line, held, taken), (other, other_line)) = if place_ab >= place_ba {
            ((fa, la, a, b), (fb, lb))
        } else {
            ((fb, lb, b, a), (fa, la))
        };
        out.push(Located {
            file: program.facts[at].file.clone(),
            line,
            columns: None,
            rule: "lock-order-inversion",
            cwe: 833,
            severity: Severity::Medium,
            message: format!(
                "`{taken}` is locked here while `{held}` is held, but `{}` ({}) locks `{held}` \
                 while holding `{taken}`. Two threads running both can each take one lock and \
                 wait forever for the other.",
                program.facts[other].name,
                program.place(other, other_line),
            ),
        });
    }
}
