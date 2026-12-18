//! The Agent pane: what an agent served this project has asked, newest
//! first, each with the first line of its answer. A click on a call goes
//! where it was looking; with "Follow the agent", each call goes there as
//! it comes.

use std::collections::{BTreeMap, VecDeque};
use std::path::Path;
use std::time::{Duration, Instant};

use egui::RichText;

use super::aavr_view::{AavrAction, AavrView, Launcher};
use super::agent_bridge::{AgentEvent, Serving};
use super::layout::Layout;
use super::pane_bar::{self, Edge};
use super::visible::visible;
use crate::agent::session::Event as AgentStep;
use crate::mcp::dispatch::Place;
use crate::mcp::tools::verdicts::VerdictChange;
use std::sync::mpsc::SyncSender;

/// Calls kept; older ones give way.
const MAX_EVENTS: usize = 500;
const DEFAULT_WIDTH: f32 = 380.0;
/// The narrowest the pane can be dragged, and the width it recovers to if a
/// stale or ballooned size is ever loaded (SrcWranglr owns the width — see
/// `pane_bar::owned_right_pane`).
const MIN_WIDTH: f32 = 280.0;
/// Risky verdicts awaiting approval kept at most. High enough that a busy
/// session won't hit it; the agent is told if it does.
const MAX_PENDING: usize = 1000;
const ERROR_COLOR: egui::Color32 = egui::Color32::from_rgb(0xE0, 0x6C, 0x6C);
const PENDING_COLOR: egui::Color32 = egui::Color32::from_rgb(0xE0, 0x9A, 0x4C);
const NEXT_COLOR: egui::Color32 = egui::Color32::from_rgb(0x5A, 0xA0, 0xF0);
/// Positive colour for the "reused SrcWranglr analysis" tally.
const REUSE_COLOR: egui::Color32 = egui::Color32::from_rgb(0x5A, 0xC0, 0x8A);
/// Height of the in-app transcript scroll area.
const LIST_HEIGHT: f32 = 260.0;
/// How often ages are redrawn while calls are shown.
const AGE_REFRESH: Duration = Duration::from_secs(10);
/// What ticking "Auto-approve everything" gives away.
const AUTO_APPROVE_HINT: &str = "The agent runs every command and applies every verdict without \
     asking you, including dismissals and verdicts on possible prompt injections. Code under \
     audit can steer an agent, so this lets that code run commands on this machine. Off each \
     time SrcWranglr starts.";

/// Whether a tool call reused SrcWranglr's precomputed analysis, read raw
/// source, or acted (a write, command, or scan).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ToolKind {
    /// Reuses the index or an analysis SrcWranglr already ran.
    Analysis,
    /// Reads raw source to reason by hand.
    Source,
    /// A write, command, or other action.
    Action,
}

/// Classify an in-app tool by what it means for reuse of SrcWranglr's work.
/// The analysis set mirrors the read tools in `crate::agent::tools`.
fn tool_kind(name: &str) -> ToolKind {
    match name {
        "overview" | "find_symbol" | "findings" | "input_paths" | "fuzz_targets"
        | "fuzz_harness" | "trace" | "callers" | "callees" | "xrefs" | "library_calls"
        | "strings" | "notes" => ToolKind::Analysis,
        "function_source" | "read_source" => ToolKind::Source,
        // add_note, set_verdict, journal_entry, draft_rule, import_sarif, run_command, …
        _ => ToolKind::Action,
    }
}

/// A tally of the current run's tool calls, grouped for the reuse summary.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(super) struct ToolUsage {
    /// Calls that reused SrcWranglr's index or analyses.
    pub analysis: usize,
    /// Calls that read raw source.
    pub source: usize,
    /// Writes, commands, and other actions.
    pub action: usize,
    /// The analysis tools used, most-used first then by name, for the breakdown.
    pub analysis_breakdown: Vec<(String, usize)>,
}

impl ToolUsage {
    fn is_empty(&self) -> bool {
        self.analysis == 0 && self.source == 0 && self.action == 0
    }
}

pub struct AgentPanel {
    is_open: bool,
    /// Newest first.
    events: VecDeque<AgentEvent>,
    /// All calls since the project opened, kept or not.
    calls: usize,
    is_following: bool,
    tab: Tab,
    /// Risky writes the agent asked for, waiting for the user's yes/no.
    pending: Vec<VerdictChange>,
    /// The in-app agent's transcript (is_error, line), newest last.
    in_app_log: Vec<(bool, String)>,
    /// How many times the current run called each tool, for the reuse summary.
    in_app_tool_calls: BTreeMap<String, usize>,
    /// Commands the in-app agent wants to run, each blocking until the
    /// user approves or denies it.
    commands: Vec<(String, SyncSender<bool>)>,
    /// Whether an in-app run is going.
    in_app_running: bool,
    /// Whether the agent's commands and risky verdicts go through without
    /// asking. Not saved: off each time the app starts.
    is_auto_approving: bool,
    pub assessment: AavrView,
    /// opencode and whether it lists SrcWranglr, once looked for.
    launcher: Option<Launcher>,
    /// The pane's width, owned here rather than by egui so a long agent-log
    /// line can't balloon it and a stale size can't leave it stuck.
    width: f32,
}

impl Default for AgentPanel {
    fn default() -> Self {
        Self {
            is_open: false,
            events: VecDeque::new(),
            calls: 0,
            is_following: false,
            tab: Tab::default(),
            pending: Vec::new(),
            in_app_log: Vec::new(),
            in_app_tool_calls: BTreeMap::new(),
            commands: Vec::new(),
            in_app_running: false,
            is_auto_approving: false,
            assessment: AavrView::default(),
            launcher: None,
            width: DEFAULT_WIDTH,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Tab {
    #[default]
    Calls,
    Assessment,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentPanelAction {
    GoTo(Place),
    Assessment(AavrAction),
    /// The user approved these agent verdicts: apply them.
    ApplyVerdicts(Vec<VerdictChange>),
    /// The user rejected this many (for the status bar).
    RejectVerdicts(usize),
    /// Stop the in-app agent run.
    StopInApp,
}

impl AgentPanel {
    pub fn is_open(&self) -> bool {
        self.is_open
    }

    pub fn set_open(&mut self, is_open: bool) {
        self.is_open = is_open;
    }

    /// Puts the pane's owned width back to its default — part of a layout
    /// reset, so a pane left stuck at a bad width can always be recovered.
    pub fn reset_width(&mut self) {
        self.width = DEFAULT_WIDTH;
    }

    /// Whether each call should be shown as it comes.
    pub fn is_following(&self) -> bool {
        self.is_following
    }

    pub fn push(&mut self, event: AgentEvent) {
        self.calls += 1;
        self.events.push_front(event);
        self.events.truncate(MAX_EVENTS);
    }

    /// The agent's AAVR run (Assessment tab), whose confirmed candidates
    /// feed the Findings window.
    pub fn assessment_run(&self) -> Option<&crate::app::aavr_run::AavrRun> {
        self.assessment.run()
    }

    /// Appends a step of the in-app run to its transcript.
    pub fn push_in_app(&mut self, event: AgentStep) {
        let line = match event {
            AgentStep::Said(text) => (false, format!("agent: {text}")),
            AgentStep::Running { name, arguments } => {
                *self.in_app_tool_calls.entry(name.clone()).or_insert(0) += 1;
                (false, format!("▸ {name}  {arguments}"))
            }
            AgentStep::Result {
                name,
                is_error,
                text,
            } => {
                let first = text.lines().next().unwrap_or("").to_string();
                (is_error, format!("    {name} → {first}"))
            }
            AgentStep::Done(text) => (false, format!("✓ {text}")),
        };
        self.in_app_log.push(line);
        let overflow = self.in_app_log.len().saturating_sub(MAX_EVENTS);
        self.in_app_log.drain(..overflow);
    }

    /// The current run's tool calls grouped into reused analysis, source
    /// reads, and actions — the evidence that the agent is leaning on
    /// SrcWranglr's work rather than re-deriving it.
    pub(super) fn in_app_tool_usage(&self) -> ToolUsage {
        let mut usage = ToolUsage::default();
        for (name, &count) in &self.in_app_tool_calls {
            match tool_kind(name) {
                ToolKind::Analysis => {
                    usage.analysis += count;
                    usage.analysis_breakdown.push((name.clone(), count));
                }
                ToolKind::Source => usage.source += count,
                ToolKind::Action => usage.action += count,
            }
        }
        // Most-used analysis tools first; ties keep the name order from the map.
        usage
            .analysis_breakdown
            .sort_by_key(|(_, count)| std::cmp::Reverse(*count));
        usage
    }

    /// A one-glance summary of how the run used SrcWranglr: analysis reuse vs
    /// raw source reads vs actions, with the analysis tools broken down. This
    /// is the visible answer to "is the agent using SrcWranglr's work?".
    fn show_tool_usage(&self, ui: &mut egui::Ui) {
        let usage = self.in_app_tool_usage();
        if usage.is_empty() {
            return;
        }
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(format!("Reused SrcWranglr analysis {}×", usage.analysis))
                    .color(REUSE_COLOR)
                    .strong(),
            )
            .on_hover_text(
                "Calls that reused SrcWranglr's index and prior analyses — findings, \
                 input_paths, traces, call graph, fuzz targets and harnesses — instead of \
                 re-deriving them by reading source.",
            );
            ui.label(RichText::new(format!("· read source {}×", usage.source)).weak());
            if usage.action > 0 {
                ui.label(RichText::new(format!("· acted {}×", usage.action)).weak());
            }
        });
        if !usage.analysis_breakdown.is_empty() {
            let breakdown = usage
                .analysis_breakdown
                .iter()
                .take(8)
                .map(|(name, n)| format!("{name} {n}"))
                .collect::<Vec<_>>()
                .join(" · ");
            ui.label(RichText::new(breakdown).small().weak());
        }
    }

    /// Whether the agent's requests go through without asking.
    pub fn is_auto_approving(&self) -> bool {
        self.is_auto_approving
    }

    /// Turns auto-approval on or off. Turning it on also lets through
    /// whatever is already waiting: the commands now, the verdicts by the
    /// returned action.
    pub fn set_auto_approving(&mut self, is_on: bool) -> Option<AgentPanelAction> {
        self.is_auto_approving = is_on;
        if !is_on {
            return None;
        }
        for (_, reply) in self.commands.drain(..) {
            let _ = reply.send(true);
        }
        (!self.pending.is_empty())
            .then(|| AgentPanelAction::ApplyVerdicts(std::mem::take(&mut self.pending)))
    }

    /// Queues a command the in-app agent wants to run, for approval, or
    /// approves it at once while auto-approving.
    pub fn queue_command(&mut self, command: String, reply: SyncSender<bool>) {
        if self.is_auto_approving {
            let _ = reply.send(true);
            return;
        }
        self.commands.push((command, reply));
    }

    pub fn set_in_app_running(&mut self, running: bool) {
        // A fresh run starts with a clean transcript and no leftover command
        // approvals, so a previous run's errors don't pile up below it.
        if running {
            self.in_app_log.clear();
            self.in_app_tool_calls.clear();
            for (_, reply) in self.commands.drain(..) {
                let _ = reply.send(false);
            }
        }
        self.in_app_running = running;
    }

    /// Ends the in-app run's display; shows why if it failed.
    pub fn finish_in_app(&mut self, result: &Result<String, String>) {
        self.in_app_running = false;
        for (_, reply) in self.commands.drain(..) {
            let _ = reply.send(false);
        }
        if let Err(error) = result {
            self.in_app_log.push((true, format!("⚠ {error}")));
        }
    }

    /// Queues a risky verdict for the user to approve. False if the queue
    /// is full (so the agent can be told, not left thinking it's queued).
    pub fn queue_approval(&mut self, change: VerdictChange) -> bool {
        if self.pending.len() >= MAX_PENDING {
            return false;
        }
        self.pending.push(change);
        true
    }

    /// Forgets the calls, pending approvals and the run, for another project.
    pub fn reset(&mut self) {
        self.events.clear();
        self.calls = 0;
        self.pending.clear();
        self.in_app_log.clear();
        self.in_app_tool_calls.clear();
        // Denying frees the agent threads waiting on these.
        for (_, reply) in self.commands.drain(..) {
            let _ = reply.send(false);
        }
        self.in_app_running = false;
        self.assessment.reset();
    }

    /// Whether the Assessment tab is shown without knowing about opencode.
    pub fn needs_launcher(&self) -> bool {
        self.is_open && self.tab == Tab::Assessment && self.launcher.is_none()
    }

    pub fn set_launcher(&mut self, launcher: Launcher) {
        self.launcher = Some(launcher);
    }

    /// Draws the pane (while open) at the right of `ui`. `command` is what
    /// an agent's client runs to reach this app.
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        layout: Layout,
        serving: &Serving,
        (command, root): (&str, Option<&Path>),
    ) -> Option<AgentPanelAction> {
        if self.assessment.take_connected() {
            self.launcher = None;
        }
        let mut is_open = self.is_open;
        let mut width = self.width;
        let shown = pane_bar::owned_right_pane(
            ui,
            layout.pane_id("agent_panel"),
            &mut width,
            MIN_WIDTH,
            &mut is_open,
            |ui| self.contents(ui, serving, (command, root)),
        );
        self.width = width;
        self.is_open = is_open && self.is_open;
        shown.and_then(|shown| shown.inner)
    }

    /// The in-app agent's run, when there is one: its status, the command
    /// approvals it is waiting on, and its transcript. Stop is in the tab
    /// row, so it stays reachable from either tab.
    fn in_app_section(&mut self, ui: &mut egui::Ui) {
        if !self.in_app_running && self.in_app_log.is_empty() {
            return;
        }
        ui.separator();
        match self.in_app_running {
            true => ui.label(
                RichText::new("Agent running in SrcWranglr — Stop is by the tabs above.")
                    .color(NEXT_COLOR)
                    .strong(),
            ),
            false => ui.label(RichText::new("Agent run finished.").weak()),
        };
        self.show_tool_usage(ui);
        // Commands waiting on the user; each blocks the agent until answered.
        self.commands.retain(|(command, reply)| {
            let mut keep = true;
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(format!("Run: {}", visible(command)))
                        .monospace()
                        .color(PENDING_COLOR),
                );
                if ui.button("Approve").clicked() {
                    let _ = reply.send(true);
                    keep = false;
                }
                if ui.button("Deny").clicked() {
                    let _ = reply.send(false);
                    keep = false;
                }
            });
            keep
        });
        if !self.in_app_log.is_empty() {
            // Drag the handle at the bottom-right to grow the transcript so it
            // fills the window; egui remembers the height between runs.
            egui::Resize::default()
                .id_salt("in_app_log_resize")
                .resizable([false, true])
                .min_height(120.0)
                .default_size([ui.available_width(), LIST_HEIGHT])
                .show(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .stick_to_bottom(true)
                        .id_salt("in_app_log")
                        .show(ui, |ui| {
                            for (is_error, line) in &self.in_app_log {
                                let text = RichText::new(line).monospace().small();
                                ui.label(if *is_error {
                                    text.color(ERROR_COLOR)
                                } else {
                                    text
                                });
                            }
                        });
                });
            ui.separator();
        }
    }

    /// The "Auto-approve everything" checkbox, orange while ticked. Ticking
    /// it lets through what is already waiting.
    fn auto_approve_toggle(&mut self, ui: &mut egui::Ui) -> Option<AgentPanelAction> {
        let mut is_on = self.is_auto_approving;
        let label = match is_on {
            true => RichText::new("Auto-approve everything (the agent has full control)")
                .color(PENDING_COLOR)
                .strong(),
            false => RichText::new("Auto-approve everything"),
        };
        let toggled = ui
            .checkbox(&mut is_on, label)
            .on_hover_text(AUTO_APPROVE_HINT)
            .changed();
        if !toggled {
            return None;
        }
        self.set_auto_approving(is_on)
    }

    /// The pending approvals, each with Approve/Reject. Returns the user's
    /// choice on the first they act on.
    fn approvals(&mut self, ui: &mut egui::Ui) -> Option<AgentPanelAction> {
        if self.pending.is_empty() {
            return None;
        }
        ui.separator();
        let n = self.pending.len();
        let injections = self.pending.iter().filter(|c| c.is_injection).count();
        ui.label(
            RichText::new(format!("{} waiting for you", plural(n, "agent verdict")))
                .color(PENDING_COLOR)
                .strong(),
        );
        // Clear the whole queue in one click.
        if let Some(batch) = self.batch_buttons(ui, n, injections) {
            return Some(batch);
        }
        // Or decide them one at a time.
        let mut resolved = None;
        self.pending.retain(|change| {
            if resolved.is_some() {
                return true;
            }
            let mut keep = true;
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(format!("Mark {}", change.summary())).monospace());
                if change.is_injection {
                    ui.label(
                        RichText::new("· prompt injection")
                            .color(PENDING_COLOR)
                            .small(),
                    );
                }
                if ui.button("Approve").clicked() {
                    resolved = Some(AgentPanelAction::ApplyVerdicts(vec![change.clone()]));
                    keep = false;
                }
                if ui.button("Reject").clicked() {
                    resolved = Some(AgentPanelAction::RejectVerdicts(1));
                    keep = false;
                }
            });
            keep
        });
        resolved
    }

    /// Approve all, approve all but the prompt-injection ones, or reject
    /// all; whichever is clicked drains the queue accordingly.
    fn batch_buttons(
        &mut self,
        ui: &mut egui::Ui,
        n: usize,
        injections: usize,
    ) -> Option<AgentPanelAction> {
        let (mut all, mut safe, mut reject) = (false, false, false);
        ui.horizontal_wrapped(|ui| {
            all = ui.button(format!("Approve all ({n})")).clicked();
            if injections > 0 && injections < n {
                safe = ui
                    .button(format!("Approve all but {injections} injection"))
                    .on_hover_text("Apply every verdict except those on possible prompt injections, which stay for you to review")
                    .clicked();
            }
            reject = ui.button(format!("Reject all ({n})")).clicked();
        });
        if all {
            return Some(AgentPanelAction::ApplyVerdicts(std::mem::take(
                &mut self.pending,
            )));
        }
        if safe {
            let (apply, keep): (Vec<_>, Vec<_>) = std::mem::take(&mut self.pending)
                .into_iter()
                .partition(|c| !c.is_injection);
            self.pending = keep;
            return Some(AgentPanelAction::ApplyVerdicts(apply));
        }
        if reject {
            let count = self.pending.len();
            self.pending.clear();
            return Some(AgentPanelAction::RejectVerdicts(count));
        }
        None
    }

    fn contents(
        &mut self,
        ui: &mut egui::Ui,
        serving: &Serving,
        (command, root): (&str, Option<&Path>),
    ) -> Option<AgentPanelAction> {
        let plural = if self.calls == 1 { "" } else { "s" };
        if pane_bar::heading(
            ui,
            format!("Agent ({} call{plural})", self.calls),
            Edge::Right,
        ) {
            self.is_open = false;
        }
        match serving {
            Serving::On { .. } => ui.weak("Serving this project to agents."),
            Serving::Off(why) => ui.label(RichText::new(why).color(ERROR_COLOR)),
        };
        let mut stop = None;
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.tab, Tab::Calls, "Calls");
            ui.selectable_value(&mut self.tab, Tab::Assessment, "Assessment");
            if self.in_app_running
                && ui
                    .button(RichText::new("Stop agent").color(ERROR_COLOR))
                    .on_hover_text("Halt the in-app agent and kill anything it is running")
                    .clicked()
            {
                stop = Some(AgentPanelAction::StopInApp);
            }
        });
        // Reachable on either tab while a run is going.
        if stop.is_some() {
            return stop;
        }
        // On either tab, so it can be ticked before starting a run.
        if let Some(action) = self.auto_approve_toggle(ui) {
            return Some(action);
        }
        if self.tab == Tab::Assessment {
            let launcher = self.launcher.clone().unwrap_or_default();
            return self
                .assessment
                .show(ui, root, &launcher)
                .map(AgentPanelAction::Assessment);
        }
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.is_following, "Follow the agent")
                .on_hover_text("Show in the source what each call looks at, as it comes");
            if ui
                .add_enabled(!self.events.is_empty(), egui::Button::new("Clear"))
                .clicked()
            {
                self.events.clear();
            }
        });
        self.in_app_section(ui);
        if let Some(action) = self.approvals(ui) {
            return Some(action);
        }
        ui.separator();
        if self.events.is_empty() {
            how_to_connect(ui, command);
            return None;
        }
        ui.ctx().request_repaint_after(AGE_REFRESH);
        let now = Instant::now();
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                self.events
                    .iter()
                    .filter_map(|event| call_row(ui, event, now))
                    .last()
            })
            .inner
    }
}

fn how_to_connect(ui: &mut egui::Ui, command: &str) {
    ui.label("No agent has asked anything yet. Add SrcWranglr to your agent's MCP servers as a local server that runs:");
    ui.label(RichText::new(command).monospace());
    ui.label("For opencode, run this once in a terminal:");
    ui.label(
        RichText::new(format!("opencode mcp add --global srcwranglr -- {command}")).monospace(),
    );
    ui.weak("Then open this project in opencode. The guide's Agents section has the details.");
}

/// One call: when, what and with what, then its answer. Returns where to
/// go if it was clicked.
fn call_row(ui: &mut egui::Ui, event: &AgentEvent, now: Instant) -> Option<AgentPanelAction> {
    let asked = format!(
        "{:>7}  {}  {}",
        age(now.saturating_duration_since(event.at)),
        event.tool,
        event.asked
    );
    let asked = RichText::new(asked).monospace();
    let clicked = match &event.place {
        Some(place) => {
            // A wrapping, clickable label: a long argument line (a journal
            // entry, say) wraps to the pane instead of stretching it full
            // across the window.
            let row = ui
                .add(egui::Label::new(asked).wrap().sense(egui::Sense::click()))
                .on_hover_text(format!("Go to {}:{}", place.file, place.line));
            row.clicked().then(|| AgentPanelAction::GoTo(place.clone()))
        }
        None => {
            ui.add(egui::Label::new(asked).wrap());
            None
        }
    };
    let answer = RichText::new(format!("→ {}", event.answer)).small();
    let answer = match event.is_error {
        true => answer.color(ERROR_COLOR),
        false => answer.weak(),
    };
    ui.add(egui::Label::new(answer).wrap());
    clicked
}

/// `1 agent verdict` / `2 agent verdicts`.
fn plural(n: usize, thing: &str) -> String {
    format!("{n} {thing}{}", if n == 1 { "" } else { "s" })
}

/// `now`, `42 s`, `2 min`, `3 h`.
fn age(elapsed: Duration) -> String {
    let seconds = elapsed.as_secs();
    match seconds {
        0..=4 => "now".into(),
        5..=59 => format!("{seconds} s"),
        60..=3_599 => format!("{} min", seconds / 60),
        _ => format!("{} h", seconds / 3_600),
    }
}

#[cfg(test)]
#[path = "agent_panel_tests.rs"]
mod tests;
