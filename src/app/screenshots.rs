//! Renders the README's screenshots from the real app, offscreen.
//!
//! `make screenshots` runs this: it indexes the project in
//! `SCREENSHOT_PROJECT` (memcached, pinned in the Makefile), sets up each
//! screen the way a user would, and writes a PNG per screen to
//! `SCREENSHOT_OUT`. Ignored by `cargo test`, since it needs a GPU and a
//! project checkout. Like every test, it runs with settings of its own, so
//! the pictures show the defaults, not yours.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use egui_kittest::kittest::Queryable;
use egui_kittest::Harness;
use serde_json::{json, Value};

use super::agent_bridge::AgentEvent;
use super::launch::LaunchOptions;
use super::{Command, SrcWranglrApp, Status, SurveyTab};
use crate::agent::session::Event as AgentStep;
use crate::analysis::fuzz::FuzzTarget;
use crate::analysis::similar::Example;
use crate::analysis::trace::{trace_call, Endpoint};
use crate::analysis::{Finding, Severity};
use crate::graph::ViewMode;
use crate::mcp::dispatch::{asked, dispatch, place_of};
use crate::mcp::workspace::Workspace;

/// The window the screens are drawn in, in points.
const WINDOW: egui::Vec2 = egui::vec2(1600.0, 1000.0);
/// Drawn at Retina density, so text stays sharp when GitHub scales it down.
const PIXELS_PER_POINT: f32 = 2.0;
/// How long indexing may take before the run gives up.
const INDEX_TIMEOUT: Duration = Duration::from_secs(120);
/// Frames run after setting up a screen, so background work (a triage scan,
/// a layout) lands before the picture is taken.
const SETTLE_FRAMES: usize = 40;
const FRAME_PAUSE: Duration = Duration::from_millis(25);

type AppHarness = Harness<'static, SrcWranglrApp>;
/// A screen's file name and how to set it up.
type Shot = (&'static str, fn(&mut AppHarness));

#[test]
#[ignore = "renders the README screenshots; run it with `make screenshots`"]
fn readme_screenshots() {
    let project = env_path("SCREENSHOT_PROJECT");
    let out = env_path("SCREENSHOT_OUT");
    std::fs::create_dir_all(&out).expect("create the output folder");
    let mut harness = opened_on(&project);
    // The status bar's "Indexed … files" line, put back for each screen.
    let indexed = match &harness.state().status {
        Status::Info(text) => text.clone(),
        _ => String::new(),
    };
    for (name, set_up) in shots() {
        harness.state_mut().status = Status::Info(indexed.clone());
        set_up(&mut harness);
        settle(&mut harness);
        save(&mut harness, &out.join(format!("{name}.png")));
    }
}

/// Each screen: its file name and how to set it up.
fn shots() -> Vec<Shot> {
    vec![
        ("trail", trail),
        ("call-hierarchy", call_hierarchy),
        ("race-finding", race_finding),
        ("ipc", ipc),
        ("fuzz-targets", fuzz_targets),
        ("harness", harness_window),
        ("semgrep-rule", semgrep_rule),
        ("trace", trace),
        ("agent", agent),
    ]
}

/// The Trail view on the text protocol's command dispatcher, with the
/// symbol list.
fn trail(harness: &mut AppHarness) {
    fresh_screen(harness, ViewMode::Trail);
    let app = harness.state_mut();
    app.layout = app.layout.with_symbols_shown(true);
    select(harness, "process_command_ascii");
    fit_graph(harness);
}

/// The call tree below the connection state machine.
fn call_hierarchy(harness: &mut AppHarness) {
    fresh_screen(harness, ViewMode::CallHierarchy);
    select(harness, "drive_machine");
    fit_graph(harness);
}

/// A data race the lockset checker found, explained, with Findings open.
fn race_finding(harness: &mut AppHarness) {
    fresh_screen(harness, ViewMode::CallHierarchy);
    let index = finding_where(harness, |f| f.rule == "data-race" && f.file == "items.c");
    show_finding(harness, index);
    let app = harness.state_mut();
    app.findings_panel.set_open(true);
    app.explain_finding(index);
}

/// Project Triage's map of the IPC the code uses, two groups opened.
fn ipc(harness: &mut AppHarness) {
    fresh_screen(harness, ViewMode::Trail);
    select(harness, "server_socket");
    triage(harness, SurveyTab::Ipc);
    settle(harness);
    for group in ["Network sockets", "getaddrinfo ×", "Signals"] {
        harness.get_by_label_contains(group).click();
        harness.step();
    }
}

/// Project Triage's ranking of functions worth fuzzing.
fn fuzz_targets(harness: &mut AppHarness) {
    fresh_screen(harness, ViewMode::Trail);
    select(harness, "process_command_ascii");
    triage(harness, SurveyTab::Fuzz);
}

/// The AFL++ harness drafted for memcached's own best fuzz target.
fn harness_window(harness: &mut AppHarness) {
    fresh_screen(harness, ViewMode::Trail);
    let target = own_fuzz_target(harness);
    let app = harness.state_mut();
    app.graph_view.select(target.symbol);
    app.open_harness(target.symbol, &target.file, target.line);
    settle(harness);
    harness.get_by_label("AFL++ harness").click();
}

/// A Semgrep rule drafted from a high-severity copy.
fn semgrep_rule(harness: &mut AppHarness) {
    fresh_screen(harness, ViewMode::Trail);
    let index = finding_where(harness, |f| {
        f.severity == Severity::High && f.rule.contains("memcpy")
    });
    show_finding(harness, index);
    let app = harness.state_mut();
    let finding = app.findings.all()[index].clone();
    app.find_similar(Example {
        file: finding.file,
        first_line: finding.line,
        last_line: finding.line,
    });
}

/// A risky call traced back to outside input, in the Trace pane.
fn trace(harness: &mut AppHarness) {
    fresh_screen(harness, ViewMode::Trail);
    let index = input_reaching_finding(harness);
    show_finding(harness, index);
    let app = harness.state_mut();
    let finding = app.findings.all()[index].clone();
    app.trace_finding(&finding);
}

/// An in-app agent run: its first tool calls with SrcWranglr's real
/// answers, then a build-and-fuzz command waiting for approval. Below it,
/// the calls an outside agent (opencode, say) made earlier. Keep those:
/// with no calls the pane shows how to connect an agent, with this test
/// binary's path, which names the home folder of whoever ran it.
fn agent(harness: &mut AppHarness) {
    fresh_screen(harness, ViewMode::Trail);
    let target = own_fuzz_target(harness);
    select(harness, &target.name);
    let app = harness.state_mut();
    let ws = Workspace::from_shared(
        &app.project.name,
        app.project.root.clone(),
        std::sync::Arc::clone(&app.project.graph),
    );
    let earlier = [
        ("callers", json!({"name": "process_command_ascii"})),
        ("xrefs", json!({"name": "memcpy", "path": "proto_text.c"})),
        ("function_source", json!({"name": "process_update_command"})),
        ("trace", json!({"file": "timedrun.c", "line": 94})),
    ];
    for (n, (name, args)) in earlier.into_iter().enumerate() {
        let result = dispatch(&ws, name, args.clone(), 0);
        let answer = match &result {
            Ok(text) | Err(text) => text.lines().next().unwrap_or("").to_string(),
        };
        let minutes_ago = EARLIER_CALLS_MINUTES - n as u64;
        app.agent_panel.push(AgentEvent {
            at: Instant::now() - Duration::from_secs(minutes_ago * 60),
            tool: name.into(),
            asked: asked(&args),
            answer,
            is_error: result.is_err(),
            place: place_of(&ws, name, &args),
        });
    }
    app.agent_panel.set_in_app_running(true);
    let calls = [
        ("overview", json!({})),
        ("findings", json!({"severity": "high", "limit": 20})),
        ("input_paths", json!({"limit": 10})),
        ("findings", json!({"rule": "data-race"})),
        ("fuzz_targets", json!({"limit": 5})),
        (
            "fuzz_harness",
            json!({"name": target.name, "fuzzer": "afl"}),
        ),
    ];
    for (name, args) in calls {
        let result = dispatch(&ws, name, args.clone(), 0);
        push_call(app, name, &args, result);
    }
    let command = format!(
        "make -f fuzz_{0}.mk && timeout 600 make -f fuzz_{0}.mk fuzz",
        target.name
    );
    let args = json!({ "command": command });
    app.agent_panel.push_in_app(AgentStep::Running {
        name: "run_command".into(),
        arguments: args.to_string(),
    });
    let (reply, _) = std::sync::mpsc::sync_channel(1);
    app.agent_panel.queue_command(command, reply);
    app.agent_panel.set_open(true);
}

/// How many minutes ago the outside agent's first call was.
const EARLIER_CALLS_MINUTES: u64 = 14;

/// Shows one tool call and its answer in the in-app transcript.
fn push_call(app: &mut SrcWranglrApp, name: &str, args: &Value, result: Result<String, String>) {
    app.agent_panel.push_in_app(AgentStep::Running {
        name: name.into(),
        arguments: args.to_string(),
    });
    let (is_error, text) = match result {
        Ok(text) => (false, text),
        Err(text) => (true, text),
    };
    app.agent_panel.push_in_app(AgentStep::Result {
        name: name.into(),
        is_error,
        text,
    });
}

/// Closes what the previous screen opened, hides the symbol list, and sets
/// the graph view.
fn fresh_screen(harness: &mut AppHarness, mode: ViewMode) {
    let app = harness.state_mut();
    app.survey_view.reset();
    app.harness_view = None;
    app.similar_view = None;
    app.finding_view = None;
    app.lifetimes_view = None;
    app.findings_panel.set_open(false);
    app.trace_panel.set_open(false);
    app.agent_panel.set_open(false);
    app.graph_view.set_mode(mode);
    app.layout = app.layout.with_symbols_shown(false);
    harness.step();
}

/// Opens Project Triage on `tab`, as its menu does.
fn triage(harness: &mut AppHarness, tab: SurveyTab) {
    let ctx = harness.ctx.clone();
    harness.state_mut().run_command(Command::Triage(tab), &ctx);
}

/// Shows finding `index` in the source, as clicking it in Findings does.
fn show_finding(harness: &mut AppHarness, index: usize) {
    let app = harness.state_mut();
    let finding = app.findings.all()[index].clone();
    if let Some(symbol) = finding.symbol {
        app.graph_view.select(symbol);
    }
    app.go_to_place(finding.symbol, &finding.file, finding.line);
}

/// The best fuzz target in memcached's own code (not what it vendors).
fn own_fuzz_target(harness: &AppHarness) -> FuzzTarget {
    let app = harness.state();
    crate::analysis::fuzz::fuzz_targets(&app.project.graph, app.findings.all())
        .into_iter()
        .find(|t| !t.file.starts_with("vendor/"))
        .expect("a fuzz target in the project's own code")
}

/// The most severe finding whose call traces back to outside input.
fn input_reaching_finding(harness: &AppHarness) -> usize {
    let app = harness.state();
    let graph = &app.project.graph;
    let reaches_input = |f: &Finding| {
        let column = f.columns.map_or(0, |(start, _)| start);
        trace_call(graph, &f.file, f.line, column).is_some_and(|trace| {
            trace
                .paths
                .iter()
                .any(|p| matches!(p.endpoint, Endpoint::Input(_)))
        })
    };
    [Severity::High, Severity::Medium, Severity::Low]
        .into_iter()
        .find_map(|severity| {
            app.findings
                .all()
                .iter()
                .position(|f| f.severity == severity && reaches_input(f))
        })
        .expect("a finding outside input reaches")
}

fn finding_where(harness: &AppHarness, wanted: impl Fn(&Finding) -> bool) -> usize {
    harness
        .state()
        .findings
        .all()
        .iter()
        .position(wanted)
        .expect("the project has the finding this screen shows")
}

/// Fits the graph to its pane once it is laid out.
fn fit_graph(harness: &mut AppHarness) {
    settle(harness);
    harness.state_mut().graph_view.fit();
}

/// Selects the symbol named `name`, as clicking it would.
fn select(harness: &mut AppHarness, name: &str) {
    let app = harness.state_mut();
    let id = app
        .project
        .find(name)
        .unwrap_or_else(|| panic!("{name} isn't in the project"));
    app.graph_view.select(id);
}

/// The app with `project` indexed and loaded.
fn opened_on(project: &Path) -> AppHarness {
    let options = LaunchOptions {
        project: Some(project.to_path_buf()),
        ..LaunchOptions::default()
    };
    let mut harness = Harness::builder()
        // As eframe does for the app: glyphs its fonts lack (⌘) come from the system.
        .with_context_setup(|ctx| {
            ctx.add_font_provider(std::sync::Arc::new(
                egui_system_font_provider::SystemFontProvider::new(),
            ));
        })
        .with_size(WINDOW)
        .with_pixels_per_point(PIXELS_PER_POINT)
        .wgpu()
        .build_eframe(move |cc| SrcWranglrApp::new(&cc.egui_ctx, None, options));
    harness.set_render_cursor(false);
    let started = Instant::now();
    while harness.state().job.is_some() || !harness.state().is_project_open {
        assert!(started.elapsed() < INDEX_TIMEOUT, "indexing took too long");
        harness.step();
        std::thread::sleep(FRAME_PAUSE);
    }
    harness
}

/// Runs frames until background work lands, with nothing hovered.
fn settle(harness: &mut AppHarness) {
    harness.remove_cursor();
    for _ in 0..SETTLE_FRAMES {
        harness.step();
        std::thread::sleep(FRAME_PAUSE);
    }
}

fn save(harness: &mut AppHarness, path: &Path) {
    let image = harness.render().expect("render the window");
    image
        .save(path)
        .unwrap_or_else(|e| panic!("write {}: {e}", path.display()));
    eprintln!("wrote {}", path.display());
}

fn env_path(name: &str) -> PathBuf {
    std::env::var_os(name)
        .map(PathBuf::from)
        .unwrap_or_else(|| panic!("set {name}; `make screenshots` does"))
}
