//! Concurrency bugs, found statically as Findings:
//!
//! - **data races** — shared data (globals and statics) touched by code
//!   that runs concurrently, at least one a write, with no lock held in
//!   common (`data_race.rs`, a lockset check over the call graph);
//! - **lock misuse** — a lock left held on a return other paths unlock on,
//!   taken or released twice, and lock-order inversion (`misuse.rs`);
//! - **signal-handler races** — non-async-signal-safe calls in a handler,
//!   and handler writes to non-`volatile sig_atomic_t` globals (`signal.rs`);
//! - **check-then-use** — TOCTOU on a file path, and kernel double fetch
//!   from user memory (`toctou.rs`).
//!
//! Every function body is walked once (`walk.rs`) carrying the locks held
//! for certain on each path; the checks reason over what that walk recorded
//! (`facts.rs`). Syntactic and name-based — leads to confirm, tuned to stay
//! quiet when unsure (an unknown lock call counts as protection, a lock the
//! function never releases is a wrapper, not a leak).

mod data_race;
mod facts;
mod globals;
mod ident;
mod lockstate;
mod misuse;
mod names;
mod program;
mod signal;
mod summary;
mod syntax;
mod toctou;
mod walk;
mod workers;

use std::collections::{HashMap, HashSet};

use facts::FnFacts;
use globals::{split_field, Globals, SharedVar};
use program::Program;
use summary::{LockSummary, Summaries};

use crate::analysis::{Finding, Severity};
use crate::index::functions_holding_lines;
use crate::model::CodeGraph;

/// The tool stamped on race findings.
pub const TOOL: &str = "SrcWranglr races";

/// One finding before its enclosing symbol is resolved.
struct Located {
    file: String,
    line: u32,
    columns: Option<(u32, u32)>,
    rule: &'static str,
    cwe: u32,
    severity: Severity,
    message: String,
}

/// The shared variables by key, globals and function statics alike.
struct Vars<'a> {
    globals: &'a Globals,
    statics: HashMap<&'a str, &'a SharedVar>,
}

impl Vars<'_> {
    /// The variable an access key is on (a field access: its struct).
    fn get(&self, key: &str) -> Option<&SharedVar> {
        let (var, _) = split_field(key);
        self.statics
            .get(var)
            .copied()
            .or_else(|| self.globals.var(var))
    }

    /// What an access key names, as written: `counter`, `g.drain_output`.
    fn name(&self, key: &str) -> String {
        let (var, field) = split_field(key);
        let name = self.get(var).map_or(var, |var| var.name.as_str());
        match field {
            Some(field) => format!("{name}.{field}"),
            None => name.to_string(),
        }
    }
}

/// Every concurrency finding across the project.
pub fn findings(graph: &CodeGraph) -> Vec<Finding> {
    let mut files: Vec<(&str, &str)> = graph
        .file_contents
        .iter()
        .map(|(file, source)| (file.as_str(), source.as_str()))
        .collect();
    files.sort_unstable();
    // Two passes, parsing twice rather than holding every tree: a global
    // used in one file may be declared only in another, and a lock wrapper
    // called in one file defined in another.
    let Some(declared) = declarations(&files) else {
        eprintln!("race checks: a worker failed while reading declarations; skipped");
        return Vec::new();
    };
    let Some(all_facts) = walk_all(&files, &declared) else {
        eprintln!("race checks: a worker failed while walking functions; skipped");
        return Vec::new();
    };
    let globals = declared.globals;
    let program = Program::new(&all_facts);
    let vars = Vars {
        globals: &globals,
        statics: all_facts
            .iter()
            .flat_map(|f| f.statics.iter())
            .map(|(key, var)| (key.as_str(), var))
            .collect(),
    };
    let mut found = Vec::new();
    misuse::check(&program, &mut found);
    data_race::check(&program, &vars, &mut found);
    signal::check(&program, &vars, &mut found);
    toctou::check(&program, &mut found);
    found.sort_by(|a, b| (&a.file, a.line, a.rule).cmp(&(&b.file, b.line, b.rule)));
    locate(graph, found)
}

/// Pass two: every function walked, in the files with bodies to walk.
/// `None` if a worker failed.
fn walk_all(files: &[(&str, &str)], declared: &Declared) -> Option<Vec<FnFacts>> {
    let files: Vec<(&str, &str)> = files
        .iter()
        .copied()
        .filter(|(file, _)| declared.with_bodies.contains(*file))
        .collect();
    let walked = workers::per_file(&files, |parser, file, source| {
        let tree = parser.parse(source, None)?;
        let root = tree.root_node();
        Some(facts::of_file(
            file,
            source,
            root,
            &declared.globals,
            &declared.summaries,
        ))
    })?;
    Some(walked.into_iter().flatten().collect())
}

/// What pass one finds across the files.
struct Declared {
    globals: Globals,
    summaries: Summaries,
    /// The files defining a function worth walking (most headers don't).
    with_bodies: HashSet<String>,
}

/// Pass one: the shared variables every file declares, what each lock
/// wrapper does for its caller, and which files have bodies to walk. `None`
/// if a worker failed.
fn declarations(files: &[(&str, &str)]) -> Option<Declared> {
    let unknown = (Globals::default(), Summaries::default());
    let per_file = workers::per_file(files, |parser, file, source| {
        let tree = parser.parse(source, None)?;
        let root = tree.root_node();
        let mut declared = Globals::default();
        declared.add_file(file, source, root);
        let wrappers: Vec<(String, LockSummary)> = if names::may_take_locks(source) {
            facts::of_file(file, source, root, &unknown.0, &unknown.1)
                .into_iter()
                .filter_map(|function| Some((function.name, function.summary?)))
                .collect()
        } else {
            Vec::new()
        };
        let has_bodies = facts::defines_walkable_function(root);
        Some((file.to_string(), declared, wrappers, has_bodies))
    })?;
    let mut found = Declared {
        globals: Globals::default(),
        summaries: Summaries::default(),
        with_bodies: HashSet::new(),
    };
    for (file, declared, wrappers, has_bodies) in per_file {
        found.globals.merge(declared);
        for (name, summary) in wrappers {
            found.summaries.add(&file, &name, summary);
        }
        if has_bodies {
            found.with_bodies.insert(file);
        }
    }
    Some(found)
}

/// Attach each finding to the function holding it.
fn locate(graph: &CodeGraph, found: Vec<Located>) -> Vec<Finding> {
    let places: Vec<(&str, u32)> = found.iter().map(|f| (f.file.as_str(), f.line)).collect();
    let symbols = functions_holding_lines(graph, &places);
    found
        .into_iter()
        .zip(symbols)
        .map(|(found, symbol)| Finding {
            tool: TOOL.to_string(),
            rule: found.rule.to_string(),
            severity: found.severity,
            message: found.message,
            fix: None,
            cwe: Some(found.cwe),
            file: found.file,
            line: found.line,
            columns: found.columns,
            symbol,
        })
        .collect()
}

#[cfg(test)]
mod test_support {
    use crate::index::graph_of_files;

    /// One source file from its lines, so line numbers read off the index.
    pub fn lines(source: &[&str]) -> String {
        source.join("\n") + "\n"
    }

    /// (rule, line) of each finding for `source` as `a.c`, by line.
    pub fn found(source: &str) -> Vec<(String, u32)> {
        let mut all: Vec<(String, u32)> = super::findings(&graph_of_files(&[("a.c", source)]))
            .into_iter()
            .map(|f| (f.rule, f.line))
            .collect();
        all.sort_by_key(|(rule, line)| (*line, rule.clone()));
        all
    }
}

#[cfg(test)]
#[path = "tests_races.rs"]
mod tests_races;

#[cfg(test)]
#[path = "tests_signals.rs"]
mod tests_signals;
