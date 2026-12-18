//! The shared data a race can be on: file-scope variables across the
//! project (function statics are found by the walk), minus what can't race
//! — constants, atomics, thread-locals, and the locks and thread handles
//! themselves.

use std::collections::{HashMap, HashSet};

use tree_sitter::Node;

use super::names::bare;
use crate::analysis::parse::{line_of, named_children, text};

/// One shared variable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SharedVar {
    pub name: String,
    pub file: String,
    pub line: u32,
    /// Declared `volatile`: meant to be set by a signal handler. (A
    /// `sig_atomic_t` isn't shared data at all — it is an atomic type.)
    pub is_volatile: bool,
}

/// A name one declaration introduces, judged for races.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Declared {
    pub name: String,
    pub line: u32,
    /// Whether it can be raced on (not constant, atomic, thread-local or a
    /// synchronisation object).
    pub shared: bool,
    pub is_static: bool,
    pub is_volatile: bool,
}

/// Type words marking a variable that can't race: atomics, synchronisation
/// objects, thread handles and per-CPU data.
const UNSHARED_TYPES: &[&str] = &[
    "atomic",
    "mutex",
    "spinlock",
    "rwlock",
    "pthread_",
    "lock_t",
    "sem_t",
    "semaphore",
    "condition_variable",
    "cond_t",
    "once_flag",
    "critical_section",
    "srwlock",
    "thread",
    "completion",
    "wait_queue",
    "seqlock",
    "refcount",
    "kref",
    "percpu",
    "work_struct",
    "delayed_work",
    "timer_list",
    "tasklet",
    "lock_class_key",
];

/// File-scope shared variables, project-wide.
#[derive(Default)]
pub(super) struct Globals {
    /// Shared variables by key: the name for a global, file + name for a
    /// file `static`.
    vars: HashMap<String, SharedVar>,
    /// Names some file declares unshared (e.g. `extern _Atomic int x;`).
    unshared: HashSet<String>,
    /// (file, name) of every file `static`, shared or not: they hide a
    /// global of the same name in that file.
    statics: HashSet<(String, String)>,
}

impl Globals {
    /// Add the file-scope declarations of one parsed file.
    pub fn add_file(&mut self, file: &str, source: &str, root: Node) {
        let mut stack = vec![root];
        while let Some(node) = stack.pop() {
            match node.kind() {
                "declaration" => self.add_declaration(file, source, node),
                "translation_unit"
                | "linkage_specification"
                | "declaration_list"
                | "namespace_definition"
                | "preproc_ifdef"
                | "preproc_if"
                | "preproc_elif"
                | "preproc_else" => stack.extend(named_children(node)),
                _ => {}
            }
        }
    }

    /// Take in what another file's declarations added. Merged in file order,
    /// the first declaration of a name wins, as when added one by one.
    pub fn merge(&mut self, other: Globals) {
        for (key, var) in other.vars {
            self.vars.entry(key).or_insert(var);
        }
        self.unshared.extend(other.unshared);
        self.statics.extend(other.statics);
    }

    fn add_declaration(&mut self, file: &str, source: &str, node: Node) {
        for declared in declared(node, source) {
            if declared.is_static {
                self.statics
                    .insert((file.to_string(), declared.name.clone()));
            }
            let key = if declared.is_static {
                static_key(file, &declared.name)
            } else {
                declared.name.clone()
            };
            if !declared.shared {
                if !declared.is_static {
                    self.unshared.insert(declared.name);
                }
                continue;
            }
            self.vars.entry(key).or_insert(SharedVar {
                name: declared.name,
                file: file.to_string(),
                line: declared.line,
                is_volatile: declared.is_volatile,
            });
        }
    }

    /// The key of the shared variable `name` refers to in `file`, if any.
    pub fn resolve(&self, file: &str, name: &str) -> Option<String> {
        if self.statics.contains(&(file.to_string(), name.to_string())) {
            let key = static_key(file, name);
            return self.vars.contains_key(&key).then_some(key);
        }
        if self.unshared.contains(name) {
            return None;
        }
        self.vars.contains_key(name).then(|| name.to_string())
    }

    /// The shared variable stored under `key`.
    pub fn var(&self, key: &str) -> Option<&SharedVar> {
        self.vars.get(key)
    }
}

/// Separates a variable's key from a field of it in an access key, so
/// `g.a` and `g.b` of one global struct are told apart.
const FIELD: char = '\u{1e}';

/// The access key of `field` of the variable stored under `key`.
pub(super) fn field_key(key: &str, field: &str) -> String {
    format!("{key}{FIELD}{field}")
}

/// An access key split into the variable's key and the field, if any.
pub(super) fn split_field(key: &str) -> (&str, Option<&str>) {
    match key.split_once(FIELD) {
        Some((var, field)) => (var, Some(field)),
        None => (key, None),
    }
}

/// The key of a `static` scoped to `scope` (a file, or a file + function).
pub(super) fn static_key(scope: &str, name: &str) -> String {
    format!("{scope}\u{1f}{name}")
}

/// The variables one `declaration` introduces (function prototypes are
/// skipped), each judged for races.
pub(super) fn declared(declaration: Node, source: &str) -> Vec<Declared> {
    let words: Vec<&str> = named_children(declaration)
        .into_iter()
        .filter(|child| matches!(child.kind(), "storage_class_specifier" | "type_qualifier"))
        .map(|child| text(source, child))
        .collect();
    let type_text = declaration
        .child_by_field_name("type")
        .map(|node| text(source, node).to_ascii_lowercase())
        .unwrap_or_default();
    let has = |word: &str| words.contains(&word);
    let is_static = has("static");
    let thread_local = ["thread_local", "__thread", "_Thread_local"]
        .iter()
        .any(|word| has(word));
    let constant = has("const") || has("constexpr");
    let unshared_type = UNSHARED_TYPES.iter().any(|word| type_text.contains(word));
    let is_volatile = has("volatile");
    let mut cursor = declaration.walk();
    let declarators: Vec<Node> = declaration
        .children_by_field_name("declarator", &mut cursor)
        .collect();
    declarators
        .into_iter()
        .filter_map(|declarator| {
            let target = match declarator.kind() {
                "init_declarator" => declarator.child_by_field_name("declarator")?,
                _ => declarator,
            };
            if is_prototype(target) {
                return None;
            }
            let name = declared_name(target, source)?;
            let is_pointer = target.kind() == "pointer_declarator";
            let constant = (constant && !is_pointer) || is_const_pointer(target, source);
            Some(Declared {
                name,
                line: line_of(target),
                shared: !(constant || thread_local || unshared_type || has("_Atomic")),
                is_static,
                is_volatile,
            })
        })
        .collect()
}

/// A function prototype, not a variable (a function *pointer* variable is
/// written with a parenthesised declarator: `(*fp)(int)`).
fn is_prototype(declarator: Node) -> bool {
    declarator.kind() == "function_declarator"
        && declarator
            .child_by_field_name("declarator")
            .is_some_and(|inner| inner.kind() != "parenthesized_declarator")
}

/// `T *const p`: the pointer itself can't change.
fn is_const_pointer(declarator: Node, source: &str) -> bool {
    declarator.kind() == "pointer_declarator"
        && named_children(declarator)
            .into_iter()
            .any(|child| child.kind() == "type_qualifier" && text(source, child) == "const")
}

/// The name a declarator declares: `*p`, `p[8]`, `Foo::count` → its name.
pub(super) fn declared_name(declarator: Node, source: &str) -> Option<String> {
    let mut node = declarator;
    loop {
        match node.kind() {
            "identifier" | "field_identifier" => return Some(text(source, node).to_string()),
            "qualified_identifier" => return Some(bare(text(source, node)).to_string()),
            _ => {
                node = node
                    .child_by_field_name("declarator")
                    .or_else(|| node.named_child(0))?;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::parse::cpp_parser;

    fn globals_of(source: &str) -> Globals {
        let tree = cpp_parser()
            .expect("parser")
            .parse(source, None)
            .expect("tree");
        let mut globals = Globals::default();
        globals.add_file("a.c", source, tree.root_node());
        globals
    }

    #[test]
    fn plain_globals_and_file_statics_are_shared() {
        let globals = globals_of("int counter;\nstatic char *buf;\n");
        assert_eq!(
            globals.resolve("a.c", "counter").as_deref(),
            Some("counter")
        );
        let key = globals.resolve("a.c", "buf").expect("static");
        assert_eq!(globals.var(&key).map(|v| v.name.as_str()), Some("buf"));
        assert_eq!(globals.resolve("b.c", "buf"), None, "static to a.c");
    }

    #[test]
    fn what_cannot_race_is_left_out() {
        let globals = globals_of(
            "const int limit = 3;\n\
             _Atomic int hits;\n\
             std::atomic<int> total;\n\
             __thread int mine;\n\
             pthread_mutex_t m;\n\
             int f(int);\n\
             const char *name;\n",
        );
        for name in ["limit", "hits", "total", "mine", "m", "f"] {
            assert_eq!(globals.resolve("a.c", name), None, "{name}");
        }
        assert!(
            globals.resolve("a.c", "name").is_some(),
            "the pointer can change"
        );
    }

    #[test]
    fn volatiles_are_marked_and_sig_atomic_t_is_not_shared() {
        let globals = globals_of("volatile int stop;\nint plain;\nvolatile sig_atomic_t flag;\n");
        assert!(globals.var("stop").is_some_and(|v| v.is_volatile));
        assert!(globals.var("plain").is_some_and(|v| !v.is_volatile));
        assert_eq!(globals.resolve("a.c", "flag"), None);
    }
}
