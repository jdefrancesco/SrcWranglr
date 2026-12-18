//! Reading C/C++ syntax for the race walk: what a condition tests about a
//! lock call, what an assignment writes, what a call or guard names.

use tree_sitter::Node;

use super::globals::declared_name;
use super::names::{bare, LockOp};
use crate::analysis::parse::{named_children, text};

/// Longest argument text kept on a call site.
const MAX_ARG_TEXT: usize = 200;

/// What an `if` condition tests about a lock call's result: the call (or
/// the variable holding its result), and whether the condition being true
/// means the result was zero. `!trylock(&m)`, `lock(&m) != 0`, `ret == 0`.
pub(super) fn lock_test<'t>(condition: Node<'t>, source: &str) -> Option<(Node<'t>, bool)> {
    let node = unwrap_condition(condition)?;
    match node.kind() {
        "unary_expression" if operator(node, source) == "!" => {
            let (subject, zero) = lock_test(node.child_by_field_name("argument")?, source)?;
            Some((subject, !zero))
        }
        "binary_expression" => {
            let left = unwrap_condition(node.child_by_field_name("left")?)?;
            let right = unwrap_condition(node.child_by_field_name("right")?)?;
            let subject = if is_zero(right, source) {
                left
            } else if is_zero(left, source) {
                right
            } else {
                return None;
            };
            let zero = match operator(node, source) {
                "==" => true,
                "!=" | "<" | ">" => false,
                _ => return None,
            };
            matches!(subject.kind(), "call_expression" | "identifier").then_some((subject, zero))
        }
        "call_expression" | "identifier" => Some((node, false)),
        _ => None,
    }
}

/// Look through `( … )`, an `if`'s condition clause, and an assignment to
/// the value assigned (`(ret = trylock(&m))`).
pub(super) fn unwrap_condition(node: Node) -> Option<Node> {
    let mut node = node;
    loop {
        node = match node.kind() {
            "condition_clause" => node.child_by_field_name("value")?,
            "parenthesized_expression" => node.named_child(0)?,
            "assignment_expression" => node.child_by_field_name("right")?,
            _ => return Some(node),
        };
    }
}

pub(super) fn is_zero(node: Node, source: &str) -> bool {
    matches!(text(source, node), "0" | "NULL" | "nullptr" | "false")
}

pub(super) fn operator<'s>(node: Node, source: &'s str) -> &'s str {
    node.child_by_field_name("operator")
        .map(|op| text(source, op))
        .unwrap_or_default()
}

/// The variable an assignment target writes, and the field of it if the
/// target goes through one: `g` → (g), `g.f[i]` / `g->f` → (g, f), `*g` → (g).
pub(super) fn lvalue_target<'t, 's>(
    node: Node<'t>,
    source: &'s str,
) -> Option<(Node<'t>, Option<&'s str>)> {
    let mut node = node;
    let mut field = None;
    loop {
        node = match node.kind() {
            "identifier" => return Some((node, field)),
            "field_expression" => {
                field = node.child_by_field_name("field").map(|f| text(source, f));
                node.child_by_field_name("argument")?
            }
            "subscript_expression" | "pointer_expression" => {
                node.child_by_field_name("argument")?
            }
            "parenthesized_expression" => node.named_child(0)?,
            "qualified_identifier" => node.child_by_field_name("name")?,
            _ => return None,
        };
    }
}

/// `g.field` / `g->field` / `(g).field` straight off a variable: (g, field).
pub(super) fn direct_field<'t, 's>(node: Node<'t>, source: &'s str) -> Option<(Node<'t>, &'s str)> {
    let mut base = node.child_by_field_name("argument")?;
    while base.kind() == "parenthesized_expression" {
        base = base.named_child(0)?;
    }
    let field = text(source, node.child_by_field_name("field")?);
    (base.kind() == "identifier").then_some((base, field))
}

/// A literal value: `1`, `'x'`, `true`, `NULL`.
pub(super) fn is_literal(node: Node) -> bool {
    matches!(
        node.kind(),
        "number_literal" | "char_literal" | "true" | "false" | "null" | "nullptr"
    )
}

/// The name a call is made by, without a namespace or receiver.
pub(super) fn callee_name(function: Node, source: &str) -> String {
    match function.kind() {
        "field_expression" => function
            .child_by_field_name("field")
            .map(|field| text(source, field))
            .unwrap_or_default()
            .to_string(),
        _ => bare(text(source, function)).to_string(),
    }
}

/// The lock an argument-less lock call names: `LOCK()`/`UNLOCK()` → `lock`,
/// `lock_kernel()`/`unlock_kernel()` → `lock_kernel`.
pub(super) fn lock_named_by(name: &str, op: LockOp) -> String {
    let lower = bare(name).to_ascii_lowercase();
    match op {
        LockOp::Release => match lower.rfind("unlock") {
            Some(at) => format!("{}lock{}", &lower[..at], &lower[at + "unlock".len()..]),
            None => lower,
        },
        LockOp::Acquire { .. } => lower,
    }
}

/// The class a declaration's type names: `std::lock_guard<std::mutex>` →
/// `lock_guard`.
pub(super) fn type_word(type_text: &str) -> &str {
    let without_args = type_text.split('<').next().unwrap_or(type_text);
    bare(without_args)
}

/// Whether a type is a lock guard, and if so whether it holds a shared lock.
pub(super) fn guard_kind(word: &str) -> Option<bool> {
    match word {
        "lock_guard" | "unique_lock" | "scoped_lock" | "QMutexLocker" | "QWriteLocker"
        | "MutexLocker" | "MutexLock" | "AutoLock" | "ScopedLock" => Some(false),
        "shared_lock" | "QReadLocker" | "ReaderMutexLock" => Some(true),
        _ => None,
    }
}

/// The variable a constructor-style declarator declares and its arguments:
/// `g(m)`, `g{m}` — or, parsed as a function declaration (the "most vexing
/// parse"), its parameter list.
pub(super) fn constructor_args(declarator: Node, source: &str) -> (Option<String>, Vec<String>) {
    let inner = declarator.child_by_field_name("declarator");
    let name = inner.and_then(|d| declared_name(d, source));
    let list = match declarator.kind() {
        "init_declarator" => declarator
            .child_by_field_name("value")
            .filter(|value| matches!(value.kind(), "argument_list" | "initializer_list")),
        "function_declarator" => declarator.child_by_field_name("parameters"),
        _ => None,
    };
    let args = list
        .map(named_children)
        .unwrap_or_default()
        .into_iter()
        .map(|arg| text(source, arg).to_string())
        .collect();
    (name, args)
}

pub(super) fn clip(text: &str) -> String {
    match text.char_indices().nth(MAX_ARG_TEXT) {
        Some((at, _)) => text[..at].to_string(),
        None => text.to_string(),
    }
}

/// The byte columns a node spans on its line, if it stays on one line.
pub(super) fn columns_of(node: Node) -> Option<(u32, u32)> {
    let (start, end) = (node.start_position(), node.end_position());
    (start.row == end.row).then_some((start.column as u32, end.column as u32))
}

/// A call's arguments, in order, without the comments between them.
pub(super) fn arguments(call: Node) -> Vec<Node> {
    call.child_by_field_name("arguments")
        .map(named_children)
        .unwrap_or_default()
        .into_iter()
        .filter(|arg| arg.kind() != "comment")
        .collect()
}
