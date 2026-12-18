//! The project's functions as a call graph over their facts: a called name
//! resolved to definitions, and, from some starting points, every function
//! reached with the locks held on *every* way in.

use std::collections::{BTreeMap, HashMap};

use super::facts::{FnFacts, LockSet};
use super::ident;

/// How a function is entered from some starting points: the locks held on
/// every call path in, and — for a starting point itself — the window of
/// its own lines that counts (code before a thread starts, or after it is
/// joined, doesn't run alongside it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Entry {
    /// Only lines after this count (0: all).
    pub after: u32,
    /// Only lines before this count (`u32::MAX`: all).
    pub before: u32,
    pub locks: LockSet,
}

impl Entry {
    /// The whole function, entered with no lock held.
    pub fn whole() -> Entry {
        Entry::window(0, u32::MAX)
    }

    /// Lines strictly between `after` and `before`, entered with no lock held.
    pub fn window(after: u32, before: u32) -> Entry {
        Entry {
            after,
            before,
            locks: LockSet::new(),
        }
    }

    /// Whether `line` is inside the window.
    pub fn covers(&self, line: u32) -> bool {
        self.after < line && line < self.before
    }

    /// The entry over two ways in: the wider window, the locks held on both.
    fn merge(&self, other: &Entry) -> Entry {
        Entry {
            after: self.after.min(other.after),
            before: self.before.max(other.before),
            locks: self.locks.intersection(&other.locks).cloned().collect(),
        }
    }
}

/// The functions the race checks reason over.
pub(super) struct Program<'f> {
    pub facts: &'f [FnFacts],
    by_name: HashMap<&'f str, Vec<usize>>,
}

impl<'f> Program<'f> {
    pub fn new(facts: &'f [FnFacts]) -> Program<'f> {
        let mut by_name: HashMap<&str, Vec<usize>> = HashMap::new();
        for (index, function) in facts.iter().enumerate() {
            by_name
                .entry(function.name.as_str())
                .or_default()
                .push(index);
        }
        Program { facts, by_name }
    }

    /// The definitions a call to `name` from `file` may run: the one in the
    /// same file if there is one (a `static` helper), else every one.
    pub fn resolve(&self, file: &str, name: &str) -> Vec<usize> {
        let Some(all) = self.by_name.get(name) else {
            return Vec::new();
        };
        let local: Vec<usize> = all
            .iter()
            .copied()
            .filter(|&index| self.facts[index].file == file)
            .collect();
        if local.is_empty() {
            all.clone()
        } else {
            local
        }
    }

    /// The project function an argument names (a thread routine, a signal
    /// handler), if any.
    pub fn routine(&self, file: &str, argument: &str) -> Option<usize> {
        let name = ident::routine(argument)?;
        self.resolve(file, &name).first().copied()
    }

    /// Every function reached from `roots`, with how it is entered. Locks
    /// held at a call are held on entry to the callee; a callee reached
    /// several ways keeps only the locks held on all of them.
    pub fn reach(&self, roots: &[(usize, Entry)]) -> BTreeMap<usize, Entry> {
        let mut entries: BTreeMap<usize, Entry> = BTreeMap::new();
        let mut work = Vec::new();
        for (function, entry) in roots {
            enter(&mut entries, &mut work, *function, entry.clone());
        }
        while let Some(function) = work.pop() {
            let entry = entries[&function].clone();
            let facts = &self.facts[function];
            for call in facts.calls.iter().filter(|call| entry.covers(call.line)) {
                let locks: LockSet = entry.locks.union(&call.held).cloned().collect();
                for callee in self.resolve(&facts.file, &call.callee) {
                    let incoming = Entry {
                        locks: locks.clone(),
                        ..Entry::whole()
                    };
                    enter(&mut entries, &mut work, callee, incoming);
                }
            }
        }
        entries
    }

    /// Who calls each function: (caller, line of the call).
    pub fn callers(&self) -> HashMap<usize, Vec<(usize, u32)>> {
        let mut callers: HashMap<usize, Vec<(usize, u32)>> = HashMap::new();
        for (index, facts) in self.facts.iter().enumerate() {
            for call in &facts.calls {
                for callee in self.resolve(&facts.file, &call.callee) {
                    callers.entry(callee).or_default().push((index, call.line));
                }
            }
        }
        callers
    }

    /// `file:line` for messages.
    pub fn place(&self, function: usize, line: u32) -> String {
        format!("{}:{line}", self.facts[function].file)
    }
}

/// Record `incoming` as a way into `function`, queueing it if that changed
/// how it is entered.
fn enter(
    entries: &mut BTreeMap<usize, Entry>,
    work: &mut Vec<usize>,
    function: usize,
    incoming: Entry,
) {
    match entries.get_mut(&function) {
        None => {
            entries.insert(function, incoming);
            work.push(function);
        }
        Some(existing) => {
            let merged = existing.merge(&incoming);
            if merged != *existing {
                *existing = merged;
                work.push(function);
            }
        }
    }
}
