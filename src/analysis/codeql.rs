//! CodeQL, run by SrcWranglr as an analyzer: it builds a database of the
//! C/C++ code without compiling it (`--build-mode=none`, so any checkout
//! works), runs GitHub's security-extended queries on it, and writes a
//! SARIF report, read like an imported one. Both live in a folder of the
//! run's own, never in the project.

use std::path::{Path, PathBuf};

use super::sarif;
use super::tools::{project_relative, Scan, Step};
use super::{Finding, AAVR_DIR};

/// The name its findings go under.
pub const TOOL: &str = "CodeQL";
pub const PROGRAM: &str = "codeql";
/// GitHub's broader security queries for C and C++. `--download` fetches
/// the pack the first time, if it isn't installed; nothing of the project
/// is sent.
const QUERIES: &str = "codeql/cpp-queries:codeql-suites/cpp-security-extended.qls";
const DATABASE: &str = "database";
const REPORT: &str = "results.sarif";
/// The run's settings, written in its folder before it starts.
const CONFIG: &str = "config.yml";

/// The files the run needs in its folder `work` before it starts: its
/// settings, which keep the agent's work folder out of the database (a
/// harness's `main` or copied functions confuse CodeQL about the
/// project's own, hiding real findings).
pub fn files(work: &Path) -> Vec<(PathBuf, String)> {
    let config = format!("paths-ignore:\n  - \"**/{AAVR_DIR}\"\n");
    vec![(work.join(CONFIG), config)]
}

/// Where the run's report goes in its folder `work`.
pub fn report_path(work: &Path) -> PathBuf {
    work.join(REPORT)
}

/// The two programs that analyze `target`: build the database in `work`,
/// then run the queries on it into the report.
pub fn steps(target: &Path, work: &Path) -> Vec<Step> {
    let path = |p: &Path| p.to_string_lossy().into_owned();
    let database = path(&work.join(DATABASE));
    let create = [
        "database",
        "create",
        &database,
        "--language=cpp",
        "--build-mode=none",
        &format!("--source-root={}", path(target)),
        &format!("--codescanning-config={}", path(&work.join(CONFIG))),
        // As many threads as there are cores.
        "--threads=0",
    ];
    let analyze = [
        "database",
        "analyze",
        &database,
        QUERIES,
        "--format=sarif-latest",
        &format!("--output={}", path(&report_path(work))),
        "--download",
        "--threads=0",
    ];
    [create.as_slice(), analyze.as_slice()]
        .into_iter()
        .map(|args| {
            (
                PROGRAM.to_string(),
                args.iter().map(|a| a.to_string()).collect(),
            )
        })
        .collect()
}

/// The findings in CodeQL's `report`. Its paths are relative to the folder
/// it scanned, so they're made relative to the project; results in files
/// the project's index doesn't hold are left out, as in an import.
pub fn parse(report: &str, scan: &Scan) -> Result<Vec<Finding>, String> {
    let folder = project_relative(&scan.target.to_string_lossy(), scan.root)
        .map(|folder| format!("{folder}/"))
        .unwrap_or_default();
    let in_project = |file: &str| format!("{folder}{file}");
    let imported = sarif::parse(report, scan.target, |file| {
        scan.graph
            .file_contents
            .get(&in_project(file))
            .map(String::as_str)
    })?;
    Ok(imported
        .tools
        .into_iter()
        .flat_map(|(_, found)| found)
        .map(|finding| Finding {
            tool: TOOL.to_string(),
            file: in_project(&finding.file),
            ..finding
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::graph_of_files;

    fn report(uri: &str, line: u32) -> String {
        format!(
            r#"{{"runs": [{{"tool": {{"driver": {{"name": "CodeQL"}}}},
              "results": [{{"ruleId": "cpp/unbounded-write", "level": "error",
                "message": {{"text": "This write may overflow"}},
                "locations": [{{"physicalLocation": {{
                  "artifactLocation": {{"uri": "{uri}", "uriBaseId": "%SRCROOT%"}},
                  "region": {{"startLine": {line}, "startColumn": 3, "endColumn": 9}}}}}}]}}]}}]}}"#
        )
    }

    #[test]
    fn steps_build_a_database_without_compiling_then_run_the_security_queries() {
        let steps = steps(Path::new("/p"), Path::new("/w"));
        let [(create_program, create), (analyze_program, analyze)] = steps.as_slice() else {
            panic!("two steps: {steps:?}");
        };
        assert_eq!(
            (create_program.as_str(), analyze_program.as_str()),
            ("codeql", "codeql")
        );
        for arg in [
            "/w/database",
            "--language=cpp",
            "--build-mode=none",
            "--source-root=/p",
            "--codescanning-config=/w/config.yml",
        ] {
            assert!(create.contains(&arg.to_string()), "{arg}: {create:?}");
        }
        for arg in [
            "/w/database",
            "codeql/cpp-queries:codeql-suites/cpp-security-extended.qls",
            "--format=sarif-latest",
            "--output=/w/results.sarif",
        ] {
            assert!(analyze.contains(&arg.to_string()), "{arg}: {analyze:?}");
        }
    }

    #[test]
    fn the_agents_work_folder_is_kept_out_of_the_database() {
        let files = files(Path::new("/w"));
        let [(path, config)] = files.as_slice() else {
            panic!("one file: {files:?}");
        };
        assert_eq!(path, Path::new("/w/config.yml"));
        assert_eq!(config, "paths-ignore:\n  - \"**/.aavr\"\n");
    }

    #[test]
    fn a_reports_findings_are_codeqls_with_project_paths() {
        let graph = graph_of_files(&[(
            "a.c",
            "void f(char *s) {\n  char b[8];\n  strcpy(b, s);\n}\n",
        )]);
        let scan = Scan {
            root: Path::new("/p"),
            target: Path::new("/p"),
            graph: &graph,
        };
        let found = parse(&report("a.c", 3), &scan).expect("parse");
        let summary: Vec<(&str, &str, &str, u32)> = found
            .iter()
            .map(|f| (f.tool.as_str(), f.rule.as_str(), f.file.as_str(), f.line))
            .collect();
        assert_eq!(summary, [("CodeQL", "cpp/unbounded-write", "a.c", 3)]);
        assert_eq!(parse(&report("gone.c", 1), &scan).expect("parse"), []);
    }

    #[test]
    fn a_folders_report_is_placed_inside_that_folder() {
        let graph = graph_of_files(&[(
            "net/a.c",
            "void f(char *s) {\n  char b[8];\n  strcpy(b, s);\n}\n",
        )]);
        let scan = Scan {
            root: Path::new("/p"),
            target: Path::new("/p/net"),
            graph: &graph,
        };
        let found = parse(&report("a.c", 3), &scan).expect("parse");
        let files: Vec<&str> = found.iter().map(|f| f.file.as_str()).collect();
        assert_eq!(files, ["net/a.c"]);
    }

    #[test]
    fn a_report_that_is_not_sarif_is_an_error() {
        let graph = crate::model::CodeGraph::default();
        let scan = Scan {
            root: Path::new("/p"),
            target: Path::new("/p"),
            graph: &graph,
        };
        assert!(parse("A fatal error occurred", &scan).is_err());
    }
}
