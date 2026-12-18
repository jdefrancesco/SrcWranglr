//! The race walk over one function body: a [`Flow`] whose state is the set
//! of locks held *for certain* on the path (a lock taken on only some paths
//! into a join is dropped there). Along the way it records shared-data
//! accesses and calls with the locks held, the order locks nest in, and
//! lock misuse:
//!
//! - a known lock still held at a `return` (or the function's end) while
//!   other paths release it — a lock wrapper that returns holding its lock
//!   never releases it, so it isn't flagged;
//! - a lock taken while already held, or released twice on one path.
//!
//! A lock call whose result says whether it took the lock (`trylock`,
//! `mutex_lock_interruptible`, a checked `pthread_mutex_lock`) is dropped
//! on the `if` arm where it failed, whether the call is tested directly or
//! through a variable. Guard objects (`std::lock_guard`, the kernel's
//! `guard(mutex)(&m)`) hold their lock until their block ends.

use std::collections::{HashMap, HashSet};

use tree_sitter::Node;

use super::facts::{Access, CallSite, FnFacts, Installed, Misuse, MisuseKind, Names, Order};
use super::globals::{declared_name, field_key, Globals};
use super::ident::normalize;
use super::lockstate::{
    held_keys, join, moved, Exit, Guard, Hold, HoldKind, LockState, Pending, Target,
};
use super::names::{self, LockOp, Success};
use super::summary::{LockSummary, Summaries};
use super::syntax::{
    arguments, callee_name, clip, columns_of, constructor_args, direct_field, guard_kind,
    is_literal, lock_named_by, lock_test, lvalue_target, operator, type_word, unwrap_condition,
};
use crate::analysis::flow::{self, Flow};
use crate::analysis::parse::{line_of, named_children, text};

/// The locks (normalised) every exit of a function holds having taken
/// them, and those every exit has released having been entered holding them.
#[derive(Debug, Default)]
pub(super) struct ExitLocks {
    pub taken: Vec<String>,
    pub dropped: Vec<String>,
}

/// Walk one function body, filling in `facts`.
pub(super) fn run(
    facts: FnFacts,
    source: &str,
    body: Node,
    globals: &Globals,
    summaries: &Summaries,
    names: Names,
) -> (FnFacts, ExitLocks) {
    let mut walker = Walker {
        source,
        body,
        globals,
        summaries,
        names,
        facts,
        guards: HashMap::new(),
        releases: HashSet::new(),
        entry_held: HashSet::new(),
        exits: Vec::new(),
        seen: HashSet::new(),
    };
    let mut state = LockState::default();
    flow::walk(&mut walker, source, body, &mut state);
    walker.finish(&state)
}

struct Walker<'a> {
    source: &'a str,
    body: Node<'a>,
    globals: &'a Globals,
    summaries: &'a Summaries,
    names: Names,
    facts: FnFacts,
    /// Guard variables (`std::unique_lock lk(m)`) → the lock they hold.
    guards: HashMap<String, Guard>,
    /// Every known lock this function releases somewhere.
    releases: HashSet<String>,
    /// Known locks released somewhere without being taken first on that
    /// path: the function is entered holding them.
    entry_held: HashSet<String>,
    /// Every way out of the function, with the locks held and released.
    exits: Vec<Exit>,
    /// Accesses recorded, to keep one per (variable, line, write).
    seen: HashSet<(String, u32, bool)>,
}

impl Flow for Walker<'_> {
    type State = LockState;

    fn expr(&mut self, node: Node, state: &mut LockState) {
        self.visit(node, state);
    }

    fn join(&self, paths: &[LockState]) -> LockState {
        join(paths)
    }

    fn assume(&mut self, condition: Node, taken: bool, state: &mut LockState) {
        let Some((subject, true_means_zero)) = lock_test(condition, self.source) else {
            return;
        };
        let pending = match subject.kind() {
            "call_expression" => {
                self.lock_target(subject)
                    .and_then(|Target { lock, call, .. }| match call.op {
                        LockOp::Acquire { success, .. } => Some((lock, success)),
                        LockOp::Release => None,
                    })
            }
            _ => state
                .results
                .get(text(self.source, subject))
                .map(|pending| (pending.lock.clone(), pending.success)),
        };
        let Some((lock, success)) = pending else {
            return;
        };
        let returned_zero = true_means_zero == taken;
        let took = match success {
            Success::Always => true,
            Success::Zero => returned_zero,
            Success::NonZero => !returned_zero,
        };
        if !took {
            state.held.remove(&lock);
        }
    }

    fn exit(&mut self, node: Node, state: &LockState) {
        self.record_exit(line_of(node), false, state);
    }

    fn leave_block(&mut self, block: Node, state: &mut LockState) {
        let scope = HoldKind::Scoped(block.id());
        state.held.retain(|_, hold| hold.kind != scope);
    }
}

impl Walker<'_> {
    fn visit(&mut self, node: Node, state: &mut LockState) {
        match node.kind() {
            // Not evaluated here, or not code.
            "sizeof_expression" | "alignof_expression" | "lambda_expression" | "string_literal"
            | "comment" => {}
            "call_expression" => {
                self.call(node, state);
                self.visit_children(node, state);
            }
            "assignment_expression" => self.assignment(node, state),
            "update_expression" => {
                if let Some(target) = node.child_by_field_name("argument") {
                    self.write(target, false, state);
                }
            }
            // `g.field` / `g->field` of a shared variable is its own key.
            "field_expression" => match direct_field(node, self.source) {
                Some((ident, field)) => self.access(ident, Some(field), false, false, state),
                None => self.visit_children(node, state),
            },
            "init_declarator" => {
                let value = node.child_by_field_name("value");
                if let Some(value) = value {
                    self.visit(value, state);
                }
                let name = node
                    .child_by_field_name("declarator")
                    .and_then(|d| declared_name(d, self.source));
                if let (Some(name), Some(value)) = (name, value) {
                    self.remember_result(&name, value, state);
                }
            }
            "declaration" => {
                self.declaration(node, state);
                for child in named_children(node) {
                    if child.kind() == "init_declarator" {
                        self.visit(child, state);
                    }
                }
            }
            "initializer_pair" => {
                self.designated_handler(node);
                self.visit_children(node, state);
            }
            "identifier" => self.access(node, None, false, false, state),
            _ => self.visit_children(node, state),
        }
    }

    fn visit_children(&mut self, node: Node, state: &mut LockState) {
        for child in named_children(node) {
            self.visit(child, state);
        }
    }

    fn assignment(&mut self, node: Node, state: &mut LockState) {
        let right = node.child_by_field_name("right");
        if let Some(right) = right {
            self.visit(right, state);
        }
        let Some(left) = node.child_by_field_name("left") else {
            return;
        };
        let mut literal = false;
        if let Some(right) = right {
            self.sigaction_handler(left, right);
            if left.kind() == "identifier" {
                self.remember_result(text(self.source, left), right, state);
                literal = operator(node, self.source) == "=" && is_literal(right);
            }
        }
        self.write(left, literal, state);
        if left.kind() == "identifier" {
            moved(state, text(self.source, left));
        }
    }

    /// The target of an assignment or `++`/`--`: its base variable (or the
    /// field of it) is written; anything else in it (an index) is read.
    fn write(&mut self, target: Node, literal: bool, state: &mut LockState) {
        match lvalue_target(target, self.source) {
            Some((base, field)) => {
                self.access(base, field, true, literal, state);
                self.visit_except(target, base, state);
            }
            None => self.visit(target, state),
        }
    }

    fn visit_except(&mut self, node: Node, skip: Node, state: &mut LockState) {
        if node.id() == skip.id() {
            return;
        }
        let holds_skip =
            node.start_byte() <= skip.start_byte() && skip.end_byte() <= node.end_byte();
        if !holds_skip {
            return self.visit(node, state);
        }
        for child in named_children(node) {
            self.visit_except(child, skip, state);
        }
    }

    fn access(
        &mut self,
        ident: Node,
        field: Option<&str>,
        write: bool,
        literal: bool,
        state: &LockState,
    ) {
        let Some(key) = self.resolve(text(self.source, ident)) else {
            return;
        };
        let key = match field {
            Some(field) => field_key(&key, field),
            None => key,
        };
        let line = line_of(ident);
        if !self.seen.insert((key.clone(), line, write)) {
            return;
        }
        self.facts.accesses.push(Access {
            key,
            line,
            columns: columns_of(ident),
            write,
            literal,
            held: held_keys(state),
        });
    }

    /// The shared variable `name` means here, if any: a static local, else
    /// a global not hidden by a parameter or local.
    fn resolve(&self, name: &str) -> Option<String> {
        if let Some(key) = self.names.static_keys.get(name) {
            return Some(key.clone());
        }
        if self.names.locals.contains(name) {
            return None;
        }
        self.globals.resolve(&self.facts.file, name)
    }

    fn call(&mut self, node: Node, state: &mut LockState) {
        let Some(function) = node.child_by_field_name("function") else {
            return;
        };
        let args: Vec<String> = arguments(node)
            .into_iter()
            .map(|arg| clip(text(self.source, arg)))
            .collect();
        let line = line_of(node);
        let callee = callee_name(function, self.source);
        self.facts.calls.push(CallSite {
            callee: callee.clone(),
            line,
            columns: columns_of(function),
            args: args.clone(),
            held: held_keys(state),
            loop_id: self.loop_of(node),
        });
        // The kernel's `guard(mutex)(&m)`: held until the block ends.
        if function.kind() == "call_expression"
            && function
                .child_by_field_name("function")
                .is_some_and(|inner| text(self.source, inner) == "guard")
        {
            if let Some(lock) = args.first() {
                let scope = HoldKind::Scoped(self.enclosing_block(node));
                self.acquire(state, normalize(lock), line, false, scope);
            }
            return;
        }
        // A known primitive, else what a project function is known to do,
        // else a name that looks like a lock.
        let summaries = self.summaries;
        let summary = summaries.get(&self.facts.file, &callee);
        match (self.lock_target(node), summary) {
            (Some(target), _) if target.call.known => self.lock_call(state, target, line),
            (_, Some(summary)) => self.summarised_call(state, summary, &args, line),
            (Some(target), None) => self.lock_call(state, target, line),
            (None, None) => {}
        }
    }

    fn lock_call(&mut self, state: &mut LockState, target: Target, line: u32) {
        let Target { lock, call, scope } = target;
        match call.op {
            LockOp::Acquire { shared, .. } => {
                let kind = match scope {
                    Some(block) => HoldKind::Scoped(block),
                    None if call.known => HoldKind::Known,
                    None => HoldKind::LookAlike,
                };
                self.acquire(state, lock, line, shared, kind);
            }
            LockOp::Release => self.release(state, lock, line, call.known),
        }
    }

    /// A call to a function that takes or drops locks for its caller. Like
    /// a look-alike, it protects but is never judged as misuse.
    fn summarised_call(
        &mut self,
        state: &mut LockState,
        summary: &LockSummary,
        args: &[String],
        line: u32,
    ) {
        for lock in summary
            .releases
            .iter()
            .filter_map(|lock| lock.at_call(args))
        {
            self.release(state, lock, line, false);
        }
        for lock in summary
            .acquires
            .iter()
            .filter_map(|lock| lock.at_call(args))
        {
            self.acquire(state, lock, line, false, HoldKind::LookAlike);
        }
    }

    /// The lock a call takes or drops, and how.
    fn lock_target(&self, call: Node) -> Option<Target> {
        let function = call.child_by_field_name("function")?;
        if function.kind() == "field_expression" {
            let method = text(self.source, function.child_by_field_name("field")?);
            let lock = names::lock_method(method)?;
            let receiver = clip(text(self.source, function.child_by_field_name("argument")?));
            let receiver = normalize(&receiver);
            return Some(match self.guards.get(&receiver) {
                Some(guard) => Target {
                    lock: guard.lock.clone(),
                    call: lock,
                    scope: Some(guard.block),
                },
                None => Target {
                    lock: receiver,
                    call: lock,
                    scope: None,
                },
            });
        }
        let name = text(self.source, function);
        let lock = names::lock_call(name)?;
        let id = match arguments(call).first() {
            Some(first) => normalize(&clip(text(self.source, *first))),
            // `LOCK()` / `UNLOCK()`: the lock is named by the call.
            None if !lock.known => lock_named_by(name, lock.op),
            None => return None,
        };
        Some(Target {
            lock: id,
            call: lock,
            scope: None,
        })
    }

    fn acquire(
        &mut self,
        state: &mut LockState,
        lock: String,
        line: u32,
        shared: bool,
        kind: HoldKind,
    ) {
        if state.held.get(&lock).is_some_and(|hold| hold.moved) {
            state.held.remove(&lock);
        }
        if let Some(hold) = state.held.get_mut(&lock) {
            if hold.shared && shared {
                hold.count += 1;
            } else if kind != HoldKind::LookAlike && hold.kind != HoldKind::LookAlike {
                self.facts.misuse.push(Misuse {
                    kind: MisuseKind::DoubleLock,
                    lock,
                    line,
                    earlier: hold.line,
                    at_end: false,
                });
            }
            return;
        }
        if kind != HoldKind::LookAlike {
            for (first, hold) in &state.held {
                if hold.kind != HoldKind::LookAlike {
                    self.facts.orders.push(Order {
                        first: first.clone(),
                        then: lock.clone(),
                        line,
                    });
                }
            }
        }
        state.released.remove(&lock);
        state.held.insert(
            lock,
            Hold {
                line,
                shared,
                count: 1,
                kind,
                moved: false,
            },
        );
    }

    fn release(&mut self, state: &mut LockState, lock: String, line: u32, known: bool) {
        if known {
            self.releases.insert(lock.clone());
        }
        match state.held.get_mut(&lock) {
            Some(hold) if hold.shared && hold.count > 1 => hold.count -= 1,
            Some(_) => {
                state.held.remove(&lock);
                state.released.insert(lock, line);
            }
            None => {
                if known && !state.released.contains_key(&lock) {
                    self.entry_held.insert(lock.clone());
                }
                if let Some(&earlier) = state.released.get(&lock).filter(|_| known) {
                    self.facts.misuse.push(Misuse {
                        kind: MisuseKind::DoubleUnlock,
                        lock: lock.clone(),
                        line,
                        earlier,
                        at_end: false,
                    });
                }
                state.released.insert(lock, line);
            }
        }
    }

    /// `ret = mutex_lock_interruptible(&m)`: remember which lock `ret` says
    /// was taken, for the `if (ret)` that tests it.
    fn remember_result(&mut self, variable: &str, value: Node, state: &mut LockState) {
        let value = unwrap_condition(value).unwrap_or(value);
        if value.kind() != "call_expression" {
            state.results.remove(variable);
            return;
        }
        match self.lock_target(value) {
            Some(Target { lock, call, .. }) => {
                if let LockOp::Acquire { success, .. } = call.op {
                    if success != Success::Always {
                        state
                            .results
                            .insert(variable.to_string(), Pending { lock, success });
                    }
                }
            }
            None => {
                state.results.remove(variable);
            }
        }
    }

    /// A guard declaration (`std::lock_guard<std::mutex> g(m);`) takes its
    /// lock(s) until the block ends; a `std::thread t(worker, …)` starts a
    /// thread, recorded as a call to `thread`.
    fn declaration(&mut self, node: Node, state: &mut LockState) {
        let Some(type_node) = node.child_by_field_name("type") else {
            return;
        };
        let word = type_word(text(self.source, type_node));
        let guard = guard_kind(word);
        let starts_thread = matches!(word, "thread" | "jthread");
        if guard.is_none() && !starts_thread {
            return;
        }
        let mut cursor = node.walk();
        let declarators: Vec<Node> = node
            .children_by_field_name("declarator", &mut cursor)
            .collect();
        for declarator in declarators {
            let (name, args) = constructor_args(declarator, self.source);
            if args.is_empty() {
                continue;
            }
            if starts_thread {
                self.facts.calls.push(CallSite {
                    callee: word.to_string(),
                    line: line_of(declarator),
                    columns: None,
                    args,
                    held: held_keys(state),
                    loop_id: self.loop_of(node),
                });
                continue;
            }
            if let Some(shared) = guard {
                self.guard(node, name, &args, shared, state);
            }
        }
    }

    /// A guard object `name` constructed with `args`: it holds the locks
    /// until its block ends, unless told not to take them (`defer_lock`).
    fn guard(
        &mut self,
        node: Node,
        name: Option<String>,
        args: &[String],
        shared: bool,
        state: &mut LockState,
    ) {
        if args
            .iter()
            .any(|a| a.contains("defer_lock") || a.contains("try_to_lock"))
        {
            return;
        }
        let locks: Vec<String> = args
            .iter()
            .filter(|a| !a.contains("adopt_lock"))
            .map(|a| normalize(a))
            .collect();
        let block = self.enclosing_block(node);
        if let (Some(name), Some(first)) = (name, locks.first()) {
            let guard = Guard {
                lock: first.clone(),
                block,
            };
            self.guards.insert(name, guard);
        }
        let scope = HoldKind::Scoped(block);
        for lock in locks {
            self.acquire(state, lock, line_of(node), shared, scope);
        }
    }

    /// `sa.sa_handler = handler;`
    fn sigaction_handler(&mut self, left: Node, right: Node) {
        let is_handler = left.kind() == "field_expression"
            && left
                .child_by_field_name("field")
                .is_some_and(|field| names::is_handler_field(text(self.source, field)));
        if is_handler {
            self.facts.handlers.push(Installed {
                handler: text(self.source, right).to_string(),
                line: line_of(left),
            });
        }
    }

    /// `struct sigaction sa = { .sa_handler = handler };`
    fn designated_handler(&mut self, pair: Node) {
        let designator = pair
            .child_by_field_name("designator")
            .map(|d| text(self.source, d).trim_start_matches('.'));
        let value = pair.child_by_field_name("value");
        if let (Some(field), Some(value)) = (designator, value) {
            if names::is_handler_field(field) {
                self.facts.handlers.push(Installed {
                    handler: text(self.source, value).to_string(),
                    line: line_of(pair),
                });
            }
        }
    }

    fn record_exit(&mut self, line: u32, at_end: bool, state: &LockState) {
        let held = state
            .held
            .iter()
            .filter(|(_, hold)| hold.kind == HoldKind::Known)
            .map(|(lock, hold)| (lock.clone(), hold.line))
            .collect();
        self.exits.push(Exit {
            line,
            at_end,
            held,
            released: state.released.clone(),
        });
    }

    /// The facts, with each known lock judged across the function's exits.
    /// Most locks are balanced — not held on the way in or out — so an exit
    /// still holding one while another exit doesn't is a leak. A lock the
    /// function releases without having taken it was held on the way in, so
    /// it should be held on the way out: an exit that released it without
    /// taking it back, while another exit holds it, leaves it unlocked. A
    /// lock no exit is consistent about either way (a wrapper that only
    /// takes or only drops it) is left alone.
    fn finish(mut self, state: &LockState) -> (FnFacts, ExitLocks) {
        if !flow::terminates(self.body) {
            let end = self.body.end_position().row as u32 + 1;
            self.record_exit(end, true, state);
        }
        let exit_locks = self.exit_locks();
        let mut locks: Vec<&String> = self.releases.iter().collect();
        locks.sort();
        let mut found = Vec::new();
        for lock in locks {
            let some_exit_holds = self.exits.iter().any(|exit| exit.held.contains_key(lock));
            let some_exit_does_not = self.exits.iter().any(|exit| !exit.held.contains_key(lock));
            if !(some_exit_holds && some_exit_does_not) {
                continue;
            }
            let held_on_entry = self.entry_held.contains(lock);
            for exit in &self.exits {
                let misuse = match (held_on_entry, exit.held.get(lock), exit.released.get(lock)) {
                    (false, Some(&taken), _) => (MisuseKind::NotReleased, taken),
                    (true, None, Some(&released)) => (MisuseKind::NotRelocked, released),
                    _ => continue,
                };
                found.push(Misuse {
                    kind: misuse.0,
                    lock: lock.clone(),
                    line: exit.line,
                    earlier: misuse.1,
                    at_end: exit.at_end,
                });
            }
        }
        found.dedup_by(|a, b| a.lock == b.lock && a.line == b.line);
        self.facts.misuse.extend(found);
        (self.facts, exit_locks)
    }

    /// The function's effect on locks, as seen from its caller.
    fn exit_locks(&self) -> ExitLocks {
        let Some((first, others)) = self.exits.split_first() else {
            return ExitLocks::default();
        };
        let taken = first
            .held
            .keys()
            .filter(|lock| !self.entry_held.contains(*lock))
            .filter(|lock| others.iter().all(|exit| exit.held.contains_key(*lock)))
            .cloned()
            .collect();
        let mut dropped: Vec<String> = self
            .entry_held
            .iter()
            .filter(|lock| {
                self.exits
                    .iter()
                    .all(|exit| exit.released.contains_key(*lock))
            })
            .cloned()
            .collect();
        dropped.sort();
        ExitLocks { taken, dropped }
    }

    /// The innermost loop around a node, within this function.
    fn loop_of(&self, node: Node) -> Option<usize> {
        let mut current = node.parent();
        while let Some(parent) = current {
            if parent.id() == self.body.id() {
                return None;
            }
            if matches!(
                parent.kind(),
                "for_statement" | "while_statement" | "do_statement" | "for_range_loop"
            ) {
                return Some(parent.id());
            }
            current = parent.parent();
        }
        None
    }

    /// The `{ }` block a node sits in (the body if none nearer).
    fn enclosing_block(&self, node: Node) -> usize {
        let mut current = node.parent();
        while let Some(parent) = current {
            if parent.kind() == "compound_statement" {
                return parent.id();
            }
            current = parent.parent();
        }
        self.body.id()
    }
}
