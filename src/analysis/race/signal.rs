//! Signal-handler races. A handler — installed with `signal()` or stored
//! in a `struct sigaction` — can interrupt the program anywhere, so:
//!
//! - calling a function that isn't async-signal-safe, directly or through
//!   anything the handler calls, can corrupt the heap, stdio or a lock the
//!   interrupted code was holding, or deadlock (CWE-479 — OpenSSH's
//!   "regreSSHion" was `syslog` in a `SIGALRM` handler);
//! - writing a global the interrupted code also uses, unless it is
//!   `volatile sig_atomic_t` (or atomic), can be torn or never seen
//!   (CWE-364).

use std::collections::{BTreeMap, BTreeSet, HashSet};

use super::facts::{Access, CallSite};
use super::names;
use super::program::{Entry, Program};
use super::{Located, Vars};
use crate::analysis::Severity;

const UNSAFE_CALL: &str = "signal-unsafe-call";
const SHARED_WRITE: &str = "signal-handler-race";

/// An installed signal handler.
struct Handler {
    function: usize,
    /// The signal as written (`SIGALRM`), or "a signal".
    signal: String,
    /// Where it was installed: (function, line).
    site: (usize, u32),
}

/// Signal-handler findings across the project.
pub(super) fn check(program: &Program, vars: &Vars, out: &mut Vec<Located>) {
    let handlers = handlers(program);
    let mut in_handlers: BTreeSet<usize> = BTreeSet::new();
    let mut unsafe_calls = HashSet::new();
    let mut writes: BTreeMap<&str, (&Handler, usize, &Access)> = BTreeMap::new();
    for handler in &handlers {
        for &function in program.reach(&[(handler.function, Entry::whole())]).keys() {
            in_handlers.insert(function);
            let facts = &program.facts[function];
            for call in &facts.calls {
                if names::is_signal_unsafe(&call.callee)
                    && unsafe_calls.insert((function, call.line, call.callee.as_str()))
                {
                    out.push(unsafe_call(program, handler, function, call));
                }
            }
            for access in facts.accesses.iter().filter(|a| a.write) {
                writes
                    .entry(access.key.as_str())
                    .or_insert((handler, function, access));
            }
        }
    }
    for (key, (handler, function, write)) in writes {
        if vars.get(key).is_none_or(|var| var.is_volatile) {
            continue;
        }
        let outside = program
            .facts
            .iter()
            .enumerate()
            .filter(|(index, _)| !in_handlers.contains(index))
            .find_map(|(index, facts)| {
                facts
                    .accesses
                    .iter()
                    .find(|a| a.key == key)
                    .map(|a| program.place(index, a.line))
            });
        if let Some(used_at) = outside {
            let name = vars.name(key);
            out.push(shared_write(
                program, handler, function, write, &name, &used_at,
            ));
        }
    }
}

/// A handler's write to `name`, which the interrupted code uses at `used_at`.
fn shared_write(
    program: &Program,
    handler: &Handler,
    function: usize,
    write: &Access,
    name: &str,
    used_at: &str,
) -> Located {
    Located {
        file: program.facts[function].file.clone(),
        line: write.line,
        columns: write.columns,
        rule: SHARED_WRITE,
        cwe: 364,
        // Setting a flag to a constant is the common, milder case.
        severity: if write.literal {
            Severity::Low
        } else {
            Severity::Medium
        },
        message: format!(
            "`{name}` is written by the signal handler {} and used at {used_at} by the code it \
             interrupts. Unless it is `volatile sig_atomic_t` (or atomic), the write can be torn \
             or never seen.",
            installed(program, handler),
        ),
    }
}

/// Every installed handler that is a project function, once each.
fn handlers(program: &Program) -> Vec<Handler> {
    let mut found: Vec<Handler> = Vec::new();
    for (index, facts) in program.facts.iter().enumerate() {
        for call in facts
            .calls
            .iter()
            .filter(|c| names::installs_handler(&c.callee))
        {
            if let Some(function) = call
                .args
                .get(1)
                .and_then(|a| program.routine(&facts.file, a))
            {
                let signal = call.args.first().cloned().unwrap_or_default();
                found.push(handler(function, signal, (index, call.line)));
            }
        }
        for stored in &facts.handlers {
            if let Some(function) = program.routine(&facts.file, &stored.handler) {
                let signal = facts
                    .calls
                    .iter()
                    .find(|c| c.callee == "sigaction" && c.line >= stored.line)
                    .and_then(|c| c.args.first().cloned())
                    .unwrap_or_default();
                found.push(handler(function, signal, (index, stored.line)));
            }
        }
    }
    let mut seen = HashSet::new();
    found.retain(|h| seen.insert(h.function));
    found
}

fn handler(function: usize, signal: String, site: (usize, u32)) -> Handler {
    let signal = if signal.trim().is_empty() {
        "a signal".to_string()
    } else {
        signal.trim().to_string()
    };
    Handler {
        function,
        signal,
        site,
    }
}

fn unsafe_call(program: &Program, handler: &Handler, function: usize, call: &CallSite) -> Located {
    let direct = function == handler.function;
    let runs = if direct {
        "it runs in".to_string()
    } else {
        format!("`{}` runs it from", program.facts[function].name)
    };
    Located {
        file: program.facts[function].file.clone(),
        line: call.line,
        columns: call.columns,
        rule: UNSAFE_CALL,
        cwe: 479,
        severity: if direct {
            Severity::High
        } else {
            Severity::Medium
        },
        message: format!(
            "`{}` is not async-signal-safe, but {runs} the signal handler {}. A signal arriving \
             while the program is inside the heap, stdio or a lock can corrupt it or deadlock.",
            call.callee,
            installed(program, handler),
        ),
    }
}

/// "`on_alarm` (installed for SIGALRM at a.c:6)".
fn installed(program: &Program, handler: &Handler) -> String {
    format!(
        "`{}` (installed for {} at {})",
        program.facts[handler.function].name,
        handler.signal,
        program.place(handler.site.0, handler.site.1),
    )
}
