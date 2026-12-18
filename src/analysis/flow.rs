//! A source-order, branch-aware walk of a C/C++ function body: the
//! control-flow skeleton the memory-safety walk and the race walk share. A
//! [`Flow`] supplies the state and what each expression does to it; this
//! module decides which paths join where:
//!
//! - an `if` arm that cannot fall through (it `return`s, `goto`s, `break`s or
//!   `continue`s) is left out of the join after the `if` — the
//!   `if (err) { cleanup; return; }` idiom;
//! - a `goto` carries its state forward to its label, where it joins the
//!   code falling through (if any can) — the `goto out_unlock;` idiom;
//! - a loop body (`for`, range-`for`, `while`, `do`) may not run, so its
//!   state joins the state that skipped it;
//! - a `switch` runs one case, conditionally;
//! - a `try` block's state joins each `catch`'s, walked from the entry state;
//! - a preprocessor conditional compiles one arm, like an `if`/`else`.
//!
//! Syntactic and intraprocedural: a `goto` back to an earlier label is not
//! followed.

use std::collections::HashMap;

use tree_sitter::Node;

use super::parse::{named_children, text};

/// What one analysis tracks along the walk.
pub(crate) trait Flow {
    /// The facts that hold at a point on a path.
    type State: Clone;

    /// What an expression, or a statement that isn't control flow, does to
    /// the state.
    fn expr(&mut self, node: Node, state: &mut Self::State);

    /// The state after paths join (`paths` is never empty).
    fn join(&self, paths: &[Self::State]) -> Self::State;

    /// A `switch` body's state, since which case ran is conditional.
    fn weaken(&self, state: Self::State) -> Self::State {
        state
    }

    /// The start of an `if` arm, after its condition: `taken` says whether
    /// the condition held on this arm.
    fn assume(&mut self, _condition: Node, _taken: bool, _state: &mut Self::State) {}

    /// A `return` leaves the function with `state` (its value already seen).
    fn exit(&mut self, _node: Node, _state: &Self::State) {}

    /// Control falls out of the end of a `{ }` block.
    fn leave_block(&mut self, _block: Node, _state: &mut Self::State) {}
}

/// Syntax-tree levels a walked body may nest. The walks recurse once per
/// level, so a generated function nested thousands deep (`(a + (a + …))`)
/// would overflow the stack; real code stays well under this.
const MAX_NESTING: usize = 300;

/// Whether a function body can be walked soundly and safely. A body with a
/// parse error (macros, `#ifdef` mid-statement) has unreliable control flow,
/// which turns `free; return` plus a later use into false positives; one
/// nested deeper than [`MAX_NESTING`] could exhaust the stack. Either is
/// skipped rather than guessed at.
pub(crate) fn is_walkable(body: Node) -> bool {
    !body.has_error() && !is_too_deep(body)
}

/// Whether a body nests deeper than the walks can safely follow.
pub(crate) fn is_too_deep(body: Node) -> bool {
    is_deeper_than(body, MAX_NESTING)
}

/// Whether any node under `node` sits more than `limit` levels below it,
/// found without recursion.
fn is_deeper_than(node: Node, limit: usize) -> bool {
    let mut cursor = node.walk();
    let mut depth = 0usize;
    loop {
        if cursor.goto_first_child() {
            depth += 1;
            if depth > limit {
                return true;
            }
            continue;
        }
        loop {
            if depth == 0 {
                return false;
            }
            if cursor.goto_next_sibling() {
                break;
            }
            cursor.goto_parent();
            depth -= 1;
        }
    }
}

/// Carry `state` through one function body (or statement), in source order.
pub(crate) fn walk<F: Flow>(flow: &mut F, source: &str, node: Node, state: &mut F::State) {
    let mut walker = Walker {
        flow,
        source,
        gotos: HashMap::new(),
    };
    walker.statement(node, state);
}

struct Walker<'f, 's, F: Flow> {
    flow: &'f mut F,
    source: &'s str,
    /// The states at each `goto` not yet matched by its label, by label.
    gotos: HashMap<String, Vec<F::State>>,
}

impl<F: Flow> Walker<'_, '_, F> {
    fn statement(&mut self, node: Node, state: &mut F::State) {
        match node.kind() {
            "compound_statement" => self.block(node, state),
            "if_statement" => self.walk_if(node, state),
            "for_statement" | "for_range_loop" | "while_statement" | "do_statement" => {
                self.walk_loop(node, state)
            }
            "switch_statement" => self.walk_switch(node, state),
            "try_statement" => self.walk_try(node, state),
            // A `case`/`default` holds statements; walk them so the control
            // flow inside (e.g. a returning `if`) is tracked, not flattened.
            "case_statement" => {
                for child in named_children(node) {
                    self.statement(child, state);
                }
            }
            "labeled_statement" => {
                let label = node.child_by_field_name("label");
                for child in named_children(node)
                    .into_iter()
                    .filter(|c| Some(*c) != label)
                {
                    self.statement(child, state);
                }
            }
            "goto_statement" => {
                if let Some(label) = node.child_by_field_name("label") {
                    let label = text(self.source, label).to_string();
                    self.gotos.entry(label).or_default().push(state.clone());
                }
            }
            // A preprocessor conditional compiles only one arm, so treat it
            // like an `if`/`else`. `#elif` is itself a conditional (condition
            // + alternative); `#else` just holds statements.
            "preproc_ifdef" | "preproc_if" | "preproc_elif" => self.walk_preproc(node, state),
            "preproc_else" => {
                for stmt in preproc_body(node) {
                    self.statement(stmt, state);
                }
            }
            "return_statement" => {
                self.flow.expr(node, state);
                self.flow.exit(node, state);
            }
            _ => self.flow.expr(node, state),
        }
    }

    /// A `{ }` block's statements in order. Code after one that can't fall
    /// through is reached only by a `goto` to a label in it.
    fn block(&mut self, node: Node, state: &mut F::State) {
        let mut is_reachable = true;
        for stmt in named_children(node) {
            if stmt.kind() == "labeled_statement" {
                self.arrive(stmt, is_reachable, state);
                is_reachable = true;
            }
            self.statement(stmt, state);
            is_reachable = is_reachable && !terminates(stmt);
        }
        self.flow.leave_block(node, state);
    }

    /// At a label: the states of the `goto`s to it, joined with the code
    /// falling into it if that can. A label nothing reached yet (only a
    /// later `goto` jumps back to it) keeps the state as it is.
    fn arrive(&mut self, labeled: Node, is_reachable: bool, state: &mut F::State) {
        let Some(label) = labeled.child_by_field_name("label") else {
            return;
        };
        let mut incoming = self
            .gotos
            .remove(text(self.source, label))
            .unwrap_or_default();
        if is_reachable {
            incoming.push(state.clone());
        }
        if !incoming.is_empty() {
            *state = self.flow.join(&incoming);
        }
    }

    /// Both arms of an `if`, joined after it. An arm whose control doesn't
    /// fall through never reaches the code after the `if`, so it is left out.
    fn walk_if(&mut self, node: Node, state: &mut F::State) {
        let condition = node.child_by_field_name("condition");
        if let Some(condition) = condition {
            self.flow.expr(condition, state);
        }
        let mut arms = Vec::new();
        if let Some(consequence) = node.child_by_field_name("consequence") {
            let mut branch = state.clone();
            if let Some(condition) = condition {
                self.flow.assume(condition, true, &mut branch);
            }
            self.statement(consequence, &mut branch);
            if !terminates(consequence) {
                arms.push(branch);
            }
        }
        let mut other = state.clone();
        if let Some(condition) = condition {
            self.flow.assume(condition, false, &mut other);
        }
        match node.child_by_field_name("alternative") {
            Some(alternative) => {
                // tree-sitter-c wraps the else body in an `else_clause`.
                let body = if alternative.kind() == "else_clause" {
                    alternative.named_child(0).unwrap_or(alternative)
                } else {
                    alternative
                };
                self.statement(body, &mut other);
                if !terminates(body) {
                    arms.push(other);
                }
            }
            // No else: the other path falls through with the entry state.
            None => arms.push(other),
        }
        if !arms.is_empty() {
            *state = self.flow.join(&arms);
        }
    }

    /// A `#ifdef` / `#ifndef` / `#if` conditional (and its `#elif` chain).
    /// Only one arm is compiled, so walk it like an `if`/`else`: each arm
    /// from the entry state, an arm that can't fall through left out of the
    /// join, and no `#else` leaving a fall-through path with the entry
    /// state. Flattening the arms instead would turn two frees on mutually
    /// exclusive configurations into a false double-free.
    fn walk_preproc(&mut self, node: Node, state: &mut F::State) {
        let mut arms = Vec::new();
        let body = preproc_body(node);
        let mut branch = state.clone();
        for stmt in &body {
            self.statement(*stmt, &mut branch);
        }
        if !body.last().copied().is_some_and(terminates) {
            arms.push(branch);
        }
        match node.child_by_field_name("alternative") {
            Some(alternative) => {
                let mut branch = state.clone();
                self.statement(alternative, &mut branch);
                if !terminates(alternative) {
                    arms.push(branch);
                }
            }
            // No `#else`: the other configuration compiles none of this, so
            // that path falls through with the entry state.
            None => arms.push(state.clone()),
        }
        if !arms.is_empty() {
            *state = self.flow.join(&arms);
        }
    }

    /// A loop body may or may not run. A `for`'s initializer runs once
    /// before the loop (often reassigning, e.g. `for (tmp = list; …)`), as
    /// does a range-`for`'s range; its update runs after the body.
    fn walk_loop(&mut self, node: Node, state: &mut F::State) {
        for field in ["initializer", "right", "condition"] {
            if let Some(part) = node.child_by_field_name(field) {
                self.flow.expr(part, state);
            }
        }
        if let Some(body) = node.child_by_field_name("body") {
            let mut ran = state.clone();
            self.statement(body, &mut ran);
            if let Some(update) = node.child_by_field_name("update") {
                self.flow.expr(update, &mut ran);
            }
            *state = self.flow.join(&[state.clone(), ran]);
        }
    }

    /// A `switch`: walk the body, weakened since which case ran is
    /// conditional, joined with the path that matched no case.
    fn walk_switch(&mut self, node: Node, state: &mut F::State) {
        if let Some(condition) = node.child_by_field_name("condition") {
            self.flow.expr(condition, state);
        }
        if let Some(body) = node.child_by_field_name("body") {
            let mut inner = state.clone();
            self.statement(body, &mut inner);
            let inner = self.flow.weaken(inner);
            *state = self.flow.join(&[state.clone(), inner]);
        }
    }

    /// A `try` block and its `catch` clauses: the block runs, or is cut
    /// short and one clause runs instead, from (about) the entry state.
    fn walk_try(&mut self, node: Node, state: &mut F::State) {
        let entry = state.clone();
        let clauses = named_children(node)
            .into_iter()
            .filter(|child| child.kind() == "catch_clause")
            .filter_map(|clause| clause.child_by_field_name("body"));
        let bodies = node.child_by_field_name("body").into_iter().chain(clauses);
        let mut arms = Vec::new();
        for body in bodies {
            let mut arm = entry.clone();
            self.statement(body, &mut arm);
            if !terminates(body) {
                arms.push(arm);
            }
        }
        if !arms.is_empty() {
            *state = self.flow.join(&arms);
        }
    }
}

/// The guarded statements of a preproc conditional — its named children minus
/// the directive's macro `name`/`condition` and its `#else`/`#elif`
/// `alternative`.
fn preproc_body(node: Node) -> Vec<Node> {
    let name = node.child_by_field_name("name");
    let condition = node.child_by_field_name("condition");
    let alternative = node.child_by_field_name("alternative");
    named_children(node)
        .into_iter()
        .filter(|child| {
            Some(*child) != name && Some(*child) != condition && Some(*child) != alternative
        })
        .collect()
}

/// Whether control cannot fall out the bottom of `node` — it ends in a
/// `return`/`goto`/`break`/`continue`, or is an if/else whose arms both do.
pub(crate) fn terminates(node: Node) -> bool {
    match node.kind() {
        "return_statement" | "goto_statement" | "break_statement" | "continue_statement" => true,
        // The last *statement*, skipping a trailing comment (`return; /* ok */`).
        "compound_statement" => last_statement(&named_children(node)).is_some_and(terminates),
        "else_clause" => node.named_child(0).is_some_and(terminates),
        // `err: return -1;`: the statement after the label.
        "labeled_statement" => last_statement(&named_children(node)).is_some_and(terminates),
        "if_statement" => matches!(
            (
                node.child_by_field_name("consequence"),
                node.child_by_field_name("alternative"),
            ),
            (Some(cons), Some(alt)) if terminates(cons) && terminates(alt)
        ),
        // A `#else` arm ends where its last statement does.
        "preproc_else" => last_statement(&preproc_body(node)).is_some_and(terminates),
        // A preproc conditional terminates only if its guarded arm and its
        // `#else`/`#elif` alternative both do (no fall-through configuration).
        "preproc_ifdef" | "preproc_if" | "preproc_elif" => {
            preproc_body(node).last().copied().is_some_and(terminates)
                && node
                    .child_by_field_name("alternative")
                    .is_some_and(terminates)
        }
        _ => false,
    }
}

/// The last of `nodes` that isn't a comment.
fn last_statement<'t>(nodes: &[Node<'t>]) -> Option<Node<'t>> {
    nodes
        .iter()
        .rev()
        .find(|child| child.kind() != "comment")
        .copied()
}
