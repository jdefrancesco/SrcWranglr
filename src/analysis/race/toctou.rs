//! Check-then-use races within one function:
//!
//! - TOCTOU (CWE-367): a file checked by path (`access`, `stat`, `lstat`)
//!   and then acted on by the same path (`open`, `chmod`, `unlink`, …) —
//!   the file can be swapped, e.g. for a symlink, in between. Re-checking
//!   the opened file (`fstat`) afterwards clears it; making a directory
//!   found missing isn't reported, since it fails safely.
//! - Double fetch: user memory copied into the kernel twice
//!   (`copy_from_user`, `get_user`) from the same pointer, or a struct and
//!   one of its fields — userspace can change it between the reads, so a
//!   size or field checked on the first copy may not hold for the second.

use std::collections::HashSet;

use super::facts::{CallSite, FnFacts};
use super::ident::{normalize, same_user_memory};
use super::names;
use super::program::Program;
use super::Located;
use crate::analysis::Severity;

/// Check-then-use findings across the project.
pub(super) fn check(program: &Program, out: &mut Vec<Located>) {
    for facts in program.facts {
        let mut calls: Vec<&CallSite> = facts.calls.iter().collect();
        calls.sort_by_key(|call| call.line);
        check_paths(facts, &calls, out);
        check_fetches(facts, &calls, out);
    }
}

fn check_paths(facts: &FnFacts, calls: &[&CallSite], out: &mut Vec<Located>) {
    let checks: Vec<(&CallSite, String)> = calls
        .iter()
        .filter_map(|call| {
            let arg = call.args.get(names::path_check(&call.callee)?)?;
            Some((*call, normalize(arg)))
        })
        .collect();
    if checks.is_empty() {
        return;
    }
    let mut reported = HashSet::new();
    for call in calls {
        let Some(positions) = names::path_use(&call.callee) else {
            continue;
        };
        for path in positions
            .iter()
            .filter_map(|&position| call.args.get(position))
            .map(|arg| normalize(arg))
        {
            let Some((check, _)) = checks
                .iter()
                .find(|(check, checked)| check.line < call.line && *checked == path)
            else {
                continue;
            };
            let verified = calls
                .iter()
                .any(|c| c.line >= call.line && names::verifies_open_file(&c.callee));
            if verified || !reported.insert(call.line) {
                continue;
            }
            out.push(Located {
                file: facts.file.clone(),
                line: call.line,
                columns: call.columns,
                rule: "toctou",
                cwe: 367,
                severity: Severity::Medium,
                message: format!(
                    "`{path}` is checked with `{}` at line {}, then used with `{}` here; the \
                     file can be replaced (e.g. by a symlink) in between. Open it first and \
                     check the open file (`fstat`, `O_NOFOLLOW`) instead.",
                    check.callee, check.line, call.callee,
                ),
            });
        }
    }
}

fn check_fetches(facts: &FnFacts, calls: &[&CallSite], out: &mut Vec<Located>) {
    let fetches: Vec<(&CallSite, &str)> = calls
        .iter()
        .filter_map(|call| {
            let arg = call.args.get(names::user_fetch(&call.callee)?)?;
            Some((*call, arg.as_str()))
        })
        .collect();
    for (index, (second, source)) in fetches.iter().enumerate() {
        let first = fetches[..index]
            .iter()
            .find(|(first, earlier)| first.line < second.line && same_user_memory(earlier, source));
        if let Some((first, _)) = first {
            out.push(Located {
                file: facts.file.clone(),
                line: second.line,
                columns: second.columns,
                rule: "double-fetch",
                cwe: 367,
                severity: Severity::Medium,
                message: format!(
                    "user memory `{}` is copied in again here after line {} already read it; \
                     userspace can change it in between (a double fetch), so anything checked \
                     on the first copy may not hold for this one. Copy it once and use that copy.",
                    normalize(source),
                    first.line,
                ),
            });
        }
    }
}
