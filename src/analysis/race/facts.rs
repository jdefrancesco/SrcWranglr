//! What the race checks know about each function, gathered by one walk of
//! its body (`walk.rs`): every access to shared data and every call, each
//! with the locks held for certain at that point; the order locks nest in;
//! handlers stored into `struct sigaction`s; and lock misuse found on the way.

use std::collections::{BTreeSet, HashMap, HashSet};

use tree_sitter::Node;

use super::globals::{declared, declared_name, static_key, Globals, SharedVar};
use super::names::bare;
use super::summary::{LockSummary, Summaries};
use super::walk;
use crate::analysis::flow;
use crate::analysis::parse::{line_of, named_children, text};

/// Lock keys (`ident::lock_key`) held for certain.
pub(super) type LockSet = BTreeSet<String>;

/// Everything one function's walk found.
pub(super) struct FnFacts {
    pub file: String,
    /// The function's name, without a namespace or class.
    pub name: String,
    /// 1-based line the definition starts on.
    pub line: u32,
    pub accesses: Vec<Access>,
    pub calls: Vec<CallSite>,
    pub orders: Vec<Order>,
    pub misuse: Vec<Misuse>,
    /// Handlers stored into a `struct sigaction` field.
    pub handlers: Vec<Installed>,
    /// The function's own `static` locals, by key.
    pub statics: Vec<(String, SharedVar)>,
    /// The locks it takes or drops for its caller, if any.
    pub summary: Option<LockSummary>,
}

/// A read or write of shared data.
#[derive(Debug, Clone)]
pub(super) struct Access {
    /// The variable's key (see `Globals`).
    pub key: String,
    pub line: u32,
    pub columns: Option<(u32, u32)>,
    pub write: bool,
    /// A write of a literal value to the variable itself (`flag = 1`).
    pub literal: bool,
    pub held: LockSet,
}

/// A call, with the locks held at it.
#[derive(Debug, Clone)]
pub(super) struct CallSite {
    /// The called name without a namespace or receiver.
    pub callee: String,
    pub line: u32,
    pub columns: Option<(u32, u32)>,
    /// Each argument's source text.
    pub args: Vec<String>,
    pub held: LockSet,
    /// The innermost loop it sits in (by node id), if any: it may run many
    /// times.
    pub loop_id: Option<usize>,
}

/// Lock `then` taken while `first` was held.
#[derive(Debug, Clone)]
pub(super) struct Order {
    pub first: String,
    pub then: String,
    pub line: u32,
}

/// A lock used wrongly within one function.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum MisuseKind {
    /// Still held where a path returns, though other paths release it.
    NotReleased,
    /// Entered held, released, and not taken back on a path that returns,
    /// though other paths return holding it.
    NotRelocked,
    DoubleLock,
    DoubleUnlock,
}

#[derive(Debug, Clone)]
pub(super) struct Misuse {
    pub kind: MisuseKind,
    /// The lock as written (normalised), e.g. `d->lock`.
    pub lock: String,
    pub line: u32,
    /// The line it was taken (or released) earlier.
    pub earlier: u32,
    /// For `NotReleased`, whether the path is the function's end rather
    /// than a `return`.
    pub at_end: bool,
}

/// A handler stored into a `struct sigaction` (`sa.sa_handler = h`).
#[derive(Debug, Clone)]
pub(super) struct Installed {
    pub handler: String,
    pub line: u32,
}

/// Walk every function defined in one parsed file. A body with a parse
/// error (macros, `#ifdef` mid-statement) has unreliable control flow and
/// is skipped, as in the memory-safety walk.
pub(super) fn of_file(
    file: &str,
    source: &str,
    root: Node,
    globals: &Globals,
    summaries: &Summaries,
) -> Vec<FnFacts> {
    let mut out = Vec::new();
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        if node.kind() == "function_definition" {
            if let Some(facts) = of_function(file, source, node, globals, summaries) {
                out.push(facts);
            }
            continue;
        }
        stack.extend(named_children(node));
    }
    out.sort_by_key(|facts| facts.line);
    out
}

/// Whether a parsed file defines any function the walk would take in.
pub(super) fn defines_walkable_function(root: Node) -> bool {
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        if node.kind() == "function_definition" {
            if node
                .child_by_field_name("body")
                .is_some_and(flow::is_walkable)
            {
                return true;
            }
            continue;
        }
        stack.extend(named_children(node));
    }
    false
}

fn of_function(
    file: &str,
    source: &str,
    definition: Node,
    globals: &Globals,
    summaries: &Summaries,
) -> Option<FnFacts> {
    let body = definition.child_by_field_name("body")?;
    if !flow::is_walkable(body) {
        return None;
    }
    let name = function_name(definition, source)?;
    let scope = format!("{file}\u{1f}{name}");
    let names = Names::of(definition, body, source, &scope, file);
    let facts = FnFacts {
        file: file.to_string(),
        name,
        line: line_of(definition),
        accesses: Vec::new(),
        calls: Vec::new(),
        orders: Vec::new(),
        misuse: Vec::new(),
        handlers: Vec::new(),
        statics: names.statics.clone(),
        summary: None,
    };
    let (facts, exits) = walk::run(facts, source, body, globals, summaries, names);
    let params = parameter_names(definition, source);
    Some(FnFacts {
        summary: LockSummary::of(&params, exits.taken, exits.dropped),
        ..facts
    })
}

/// The function a definition defines: `worker`, `Server::run` → `run`.
fn function_name(definition: Node, source: &str) -> Option<String> {
    let mut declarator = definition.child_by_field_name("declarator")?;
    while declarator.kind() != "function_declarator" {
        declarator = declarator.child_by_field_name("declarator")?;
    }
    let name = declarator.child_by_field_name("declarator")?;
    Some(bare(text(source, name)).to_string())
}

/// The names a function declares itself: they hide a global of the same
/// name, except its `static` locals, which are shared data of their own.
pub(super) struct Names {
    /// Parameters and non-static locals.
    pub locals: HashSet<String>,
    /// Static locals that can race: name → key.
    pub static_keys: HashMap<String, String>,
    pub statics: Vec<(String, SharedVar)>,
}

impl Names {
    fn of(definition: Node, body: Node, source: &str, scope: &str, file: &str) -> Names {
        let mut names = Names {
            locals: parameters(definition, source),
            static_keys: HashMap::new(),
            statics: Vec::new(),
        };
        let mut stack = vec![body];
        while let Some(node) = stack.pop() {
            match node.kind() {
                "declaration" => names.add(node, source, scope, file),
                "for_range_loop" => {
                    if let Some(name) = node
                        .child_by_field_name("declarator")
                        .and_then(|d| declared_name(d, source))
                    {
                        names.locals.insert(name);
                    }
                }
                _ => {}
            }
            stack.extend(named_children(node));
        }
        names
    }

    fn add(&mut self, declaration: Node, source: &str, scope: &str, file: &str) {
        for found in declared(declaration, source) {
            if found.is_static && found.shared {
                let key = static_key(scope, &found.name);
                self.static_keys.insert(found.name.clone(), key.clone());
                self.statics.push((
                    key,
                    SharedVar {
                        name: found.name,
                        file: file.to_string(),
                        line: found.line,
                        is_volatile: found.is_volatile,
                    },
                ));
            } else {
                self.locals.insert(found.name);
            }
        }
    }
}

/// The parameter names of a function definition.
fn parameters(definition: Node, source: &str) -> HashSet<String> {
    parameter_names(definition, source)
        .into_iter()
        .flatten()
        .collect()
}

/// A function definition's parameters in order: each one's name, if named.
fn parameter_names(definition: Node, source: &str) -> Vec<Option<String>> {
    let mut declarator = definition.child_by_field_name("declarator");
    while let Some(node) = declarator {
        if node.kind() == "function_declarator" {
            break;
        }
        declarator = node.child_by_field_name("declarator");
    }
    declarator
        .and_then(|node| node.child_by_field_name("parameters"))
        .map(|list| {
            named_children(list)
                .into_iter()
                .filter(|param| param.kind() != "comment")
                .map(|param| {
                    param
                        .child_by_field_name("declarator")
                        .and_then(|d| declared_name(d, source))
                })
                .collect()
        })
        .unwrap_or_default()
}
