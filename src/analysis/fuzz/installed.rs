//! Which fuzzing toolchains are installed on this machine, so the agent
//! builds the generated harness with an engine it actually has instead of
//! hand-rolling one for a fuzzer that may be missing. It looks on the same
//! search path SrcWranglr runs its own tools from (the folders set in
//! Settings, then `PATH`, then the usual install places) — the environment
//! the in-app agent's `run_command` builds in.

use crate::analysis::fuzz::harness::Engine;
use crate::programs::SearchPath;

/// Compilers that build a libFuzzer harness: finding any means libFuzzer can
/// be built here (it ships with clang's `-fsanitize=fuzzer`).
const LIBFUZZER_PROGRAMS: &[&str] = &["clang", "clang++"];
/// AFL++'s instrumenting compilers; `afl-fuzz` alone isn't enough to build,
/// so it isn't counted.
const AFL_PROGRAMS: &[&str] = &[
    "afl-clang-fast",
    "afl-clang-fast++",
    "afl-clang-lto",
    "afl-clang-lto++",
    "afl-clang",
];

/// Which fuzzing engines can be built on this machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Installed {
    pub libfuzzer: bool,
    pub afl: bool,
}

impl Installed {
    /// What is installed, looked up on this process's search path.
    pub fn detect() -> Self {
        let search = SearchPath::from_process(&[]);
        Self::from_found(|program| search.find(program).is_some())
    }

    /// The same, from a test of whether a program is on the search path (so
    /// tests don't depend on what the machine has installed).
    pub fn from_found(found: impl Fn(&str) -> bool) -> Self {
        let any = |programs: &[&str]| programs.iter().any(|p| found(p));
        Self {
            libfuzzer: any(LIBFUZZER_PROGRAMS),
            afl: any(AFL_PROGRAMS),
        }
    }

    /// Whether `engine`'s toolchain was found.
    pub fn has(self, engine: Engine) -> bool {
        match engine {
            Engine::LibFuzzer => self.libfuzzer,
            Engine::Afl => self.afl,
        }
    }

    /// The engines found, in [`Engine::ALL`] order.
    pub fn engines(self) -> Vec<Engine> {
        Engine::ALL.into_iter().filter(|&e| self.has(e)).collect()
    }

    /// A one-line summary naming each engine and whether it is installed, for
    /// a tool result the agent reads before it builds anything.
    pub fn summary(self) -> String {
        let mark = |yes: bool| if yes { "installed" } else { "not found" };
        format!(
            "Fuzzers on this machine: libFuzzer via clang ({}); AFL++ via afl-clang-fast ({}). \
             Build the generated harness with one that is installed — don't hand-write a harness \
             or assume a fuzzer is present.",
            mark(self.libfuzzer),
            mark(self.afl)
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A lookup where only the named programs are "on the path".
    fn only(present: &'static [&'static str]) -> impl Fn(&str) -> bool {
        move |program| present.contains(&program)
    }

    #[test]
    fn detects_libfuzzer_from_clang_and_afl_from_afl_clang_fast() {
        let installed = Installed::from_found(only(&["clang", "afl-clang-fast"]));
        assert!(installed.libfuzzer && installed.afl);
        assert!(installed.has(Engine::LibFuzzer) && installed.has(Engine::Afl));
        assert_eq!(installed.engines(), vec![Engine::LibFuzzer, Engine::Afl]);
    }

    #[test]
    fn reports_afl_missing_when_only_clang_is_there() {
        let installed = Installed::from_found(only(&["clang"]));
        assert!(installed.libfuzzer && !installed.afl);
        assert_eq!(installed.engines(), vec![Engine::LibFuzzer]);
        assert!(installed
            .summary()
            .contains("AFL++ via afl-clang-fast (not found)"));
    }

    #[test]
    fn afl_fuzz_alone_does_not_count_as_buildable() {
        // afl-fuzz is the runner; building needs an instrumenting compiler.
        let installed = Installed::from_found(only(&["afl-fuzz"]));
        assert!(!installed.afl);
    }

    #[test]
    fn nothing_installed_is_reported_honestly() {
        let installed = Installed::from_found(only(&[]));
        assert!(!installed.libfuzzer && !installed.afl);
        assert!(installed.engines().is_empty());
        assert!(installed
            .summary()
            .contains("libFuzzer via clang (not found)"));
    }
}
