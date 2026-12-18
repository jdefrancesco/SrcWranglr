//! Spreading the race checks' per-file work (parsing, mostly) over a few
//! threads, each with a parser of its own.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

use tree_sitter::Parser;

use crate::analysis::parse::cpp_parser;

/// Threads to work on, at most.
const MAX_WORKERS: usize = 8;

/// Each worker's stack. Parsing a file nested thousands deep recurses inside
/// tree-sitter, so workers get the indexing thread's room. It is reserved,
/// not used, until needed.
const WORKER_STACK_BYTES: usize = 256 * 1024 * 1024;

/// What `work` makes of each `(file, source)`, in file order; a file it
/// makes nothing of is left out. `None` if a worker failed (it panicked, or
/// had no parser): what was made is then partial and can't be trusted, since
/// a missing file's locks would make other files' accesses look unprotected.
pub(super) fn per_file<T, W>(files: &[(&str, &str)], work: W) -> Option<Vec<T>>
where
    T: Send,
    W: Fn(&mut Parser, &str, &str) -> Option<T> + Sync,
{
    let workers = thread::available_parallelism()
        .map_or(1, |n| n.get())
        .clamp(1, MAX_WORKERS)
        .min(files.len().max(1));
    let next = AtomicUsize::new(0);
    let run = || -> Option<Vec<(usize, T)>> {
        let mut parser = cpp_parser()?;
        let mut done = Vec::new();
        loop {
            let index = next.fetch_add(1, Ordering::Relaxed);
            let Some((file, source)) = files.get(index) else {
                return Some(done);
            };
            if let Some(made) = work(&mut parser, file, source) {
                done.push((index, made));
            }
        }
    };
    let outcomes: Vec<Option<Vec<(usize, T)>>> = thread::scope(|scope| {
        let handles: Vec<_> = (0..workers)
            .filter_map(|_| {
                thread::Builder::new()
                    .name("race checks".into())
                    .stack_size(WORKER_STACK_BYTES)
                    .spawn_scoped(scope, run)
                    .ok()
            })
            .collect();
        if handles.is_empty() {
            return vec![run()];
        }
        handles
            .into_iter()
            .map(|handle| handle.join().ok().flatten())
            .collect()
    });
    let mut made = Vec::new();
    for outcome in outcomes {
        made.extend(outcome?);
    }
    made.sort_by_key(|(index, _)| *index);
    Some(made.into_iter().map(|(_, made)| made).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn results_come_back_in_file_order_without_the_files_left_out() {
        let files: Vec<(String, String)> = (0..50)
            .map(|i| (format!("f{i}.c"), format!("int v{i};")))
            .collect();
        let borrowed: Vec<(&str, &str)> = files
            .iter()
            .map(|(f, s)| (f.as_str(), s.as_str()))
            .collect();
        let made = per_file(&borrowed, |parser, file, source| {
            let tree = parser.parse(source, None)?;
            (!file.ends_with("7.c")).then(|| (file.to_string(), tree.root_node().kind().len()))
        })
        .expect("all workers finished");
        let names: Vec<&str> = made.iter().map(|(file, _)| file.as_str()).collect();
        let expected: Vec<String> = (0..50)
            .filter(|i| i % 10 != 7)
            .map(|i| format!("f{i}.c"))
            .collect();
        assert_eq!(names, expected);
    }

    #[test]
    fn a_worker_that_panics_spoils_the_whole_result() {
        let files = [("a.c", "int a;"), ("b.c", "int b;"), ("c.c", "int c;")];
        let made = per_file(&files, |_, file, _| {
            assert_ne!(file, "b.c", "a bug in the checks");
            Some(())
        });
        assert!(made.is_none());
    }
}
