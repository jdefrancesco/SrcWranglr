//! The state the race walk carries along a path: the locks held for
//! certain, how each was taken, and what joins keep of them.

use std::collections::BTreeMap;

use super::facts::LockSet;
use super::ident::{lock_key, root_of};
use super::names::{LockCall, Success};

/// How a held lock was taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HoldKind {
    /// A known primitive, released explicitly.
    Known,
    /// A name that only looks like a lock.
    LookAlike,
    /// A guard object, released when its block (by node id) ends.
    Scoped(usize),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Hold {
    pub(super) line: u32,
    pub(super) shared: bool,
    /// How many times a shared (reader) lock is held.
    pub(super) count: u32,
    pub(super) kind: HoldKind,
    /// The variable the lock was reached through has been assigned since
    /// (`cur = cur->next`): the same text now names another lock.
    pub(super) moved: bool,
}

/// A lock call whose result was stored in a variable, judged where the
/// variable is tested.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Pending {
    pub(super) lock: String,
    pub(super) success: Success,
}

/// A guard object (`std::unique_lock lk(m)`): the lock it holds, and the
/// block (by node id) it lives in.
#[derive(Debug, Clone)]
pub(super) struct Guard {
    pub(super) lock: String,
    pub(super) block: usize,
}

/// A lock call's target: the lock as written, the call, and the block a
/// guard object holding it lives in.
pub(super) struct Target {
    pub(super) lock: String,
    pub(super) call: LockCall,
    pub(super) scope: Option<usize>,
}

/// One way out of a function: a `return`, or falling off its end.
pub(super) struct Exit {
    pub(super) line: u32,
    pub(super) at_end: bool,
    /// Known locks held there → the line each was taken.
    pub(super) held: BTreeMap<String, u32>,
    /// Locks released on the path there → the line.
    pub(super) released: BTreeMap<String, u32>,
}

/// The locks held for certain at a point, by identity as written.
#[derive(Debug, Clone, Default)]
pub(super) struct LockState {
    pub(super) held: BTreeMap<String, Hold>,
    /// Locks released on this path (and not taken since), with the line.
    pub(super) released: BTreeMap<String, u32>,
    pub(super) results: BTreeMap<String, Pending>,
}

/// The state after paths join: only what holds on every path.
pub(super) fn join(paths: &[LockState]) -> LockState {
    let mut out = paths[0].clone();
    for path in &paths[1..] {
        out.held.retain(|lock, hold| match path.held.get(lock) {
            Some(other) => {
                hold.count = hold.count.min(other.count);
                true
            }
            None => false,
        });
        out.released
            .retain(|lock, _| path.released.contains_key(lock));
        out.results
            .retain(|variable, pending| path.results.get(variable) == Some(pending));
    }
    out
}

/// `variable` was assigned: a held lock reached through it is now named by
/// text that means another lock.
pub(super) fn moved(state: &mut LockState, variable: &str) {
    for (lock, hold) in state.held.iter_mut() {
        if root_of(lock) == variable {
            hold.moved = true;
        }
    }
}

/// The locks held, as lock keys.
pub(super) fn held_keys(state: &LockState) -> LockSet {
    state.held.keys().map(|lock| lock_key(lock)).collect()
}
