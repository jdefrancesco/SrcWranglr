//! Top-level window: menu, symbol list, graph, code panel, status bar, and
//! the lifecycle of background indexing jobs.

mod aavr_run;
mod aavr_view;
mod about;
mod agent_actions;
mod agent_bridge;
mod agent_findings;
mod agent_panel;
mod assessment;
mod background;
mod bundle;
mod bundle_actions;
mod code_panel;
mod code_panel_actions;
mod dangerous_editor;
pub(crate) mod dangerous_lists;
pub(crate) mod diag;
mod dialogs;
mod docs;
mod docs_actions;
mod docs_view;
mod editor;
mod emulate_view;
mod finding_view;
pub(crate) mod findings;
mod findings_actions;
mod findings_panel;
pub(crate) mod fonts;
mod harness_view;
mod history;
mod history_actions;
mod history_changes;
mod history_cves;
mod history_function;
mod history_panel;
mod in_app_agent;
mod journal_actions;
mod journal_view;
pub mod launch;
mod layout;
mod lifetimes_view;
mod locations;
mod log_view;
mod markdown;
mod matching;
mod matching_actions;
mod matching_panel;
mod menus;
mod note_editor;
mod notebook;
mod notes_actions;
mod notes_panel;
mod opening;
pub(crate) mod palette;
mod pane_bar;
pub(crate) mod project;
mod range;
mod readme;
mod readme_view;
mod report;
mod report_actions;
mod rule_actions;
mod rule_editor;
mod rule_files;
mod rule_library;
mod rules_view;
mod rules_wrappers;
mod sarif_actions;
#[cfg(test)]
mod screenshots;
mod session;
mod session_actions;
mod settings;
mod settings_actions;
mod settings_view;
mod shortcuts;
mod similar_actions;
mod similar_view;
mod source_tags;
mod source_tags_view;
mod strings;
mod strings_actions;
mod strings_panel;
mod survey_code;
mod survey_fuzz;
mod survey_tabs;
mod survey_view;
mod symbol_list;
mod theme;
mod todo_actions;
mod todo_panel;
mod tool_install;
mod tool_job;
mod trace_actions;
mod trace_panel;
mod triage_actions;
pub(crate) mod trust;
pub(crate) mod visible;
mod welcome;
pub(crate) mod xrefs;
mod xrefs_actions;
mod xrefs_view;

use std::path::PathBuf;

use launch::LaunchOptions;

use egui::{Color32, Key, KeyboardShortcut, Modifiers, RichText};

use crate::analysis;
use crate::analysis::reach::Reach;
use crate::graph::{Badge, GraphView, ViewMode};
use crate::index::job::IndexJob;
use crate::index::{IndexError, IndexOutcome};
use code_panel::CodePanel;
use dangerous_lists::DangerousLists;
use editor::SourcePosition;
use finding_view::FindingView;
use findings::Findings;
use findings_panel::FindingsPanel;
use layout::{Layout, SourcePlacement};
use lifetimes_view::{LifetimesOutcome, LifetimesView};
use note_editor::NoteEditor;
use notebook::Notebook;
use notes_panel::NotesPanel;
use palette::{Command, Entry, Palette};
use project::Project;
use survey_view::{SurveyAction, SurveyTab, SurveyView};
use symbol_list::{SymbolList, SymbolListAction};
use tool_job::ToolJob;
use welcome::RecentProjects;

const OPEN_SHORTCUT: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::O);
const REINDEX_SHORTCUT: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::R);
const ENTRY_POINT_SHORTCUT: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::E);
const EDITOR_SHORTCUT: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::COMMAND.plus(Modifiers::SHIFT), Key::E);
const BOOKMARK_SHORTCUT: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::D);
const NOTE_SHORTCUT: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::COMMAND.plus(Modifiers::SHIFT), Key::N);
const NOTES_PANEL_SHORTCUT: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::B);
const FINDINGS_SHORTCUT: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::COMMAND.plus(Modifiers::SHIFT), Key::R);
const TRIAGE_SHORTCUT: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::COMMAND.plus(Modifiers::SHIFT), Key::T);
const LAYOUT_SHORTCUT: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::COMMAND.plus(Modifiers::SHIFT), Key::L);
const SETTINGS_SHORTCUT: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::Comma);
const SAVE_SESSION_SHORTCUT: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::S);
const JOURNAL_SHORTCUT: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::J);
/// The symbol list's width until you drag it.
const SYMBOL_LIST_WIDTH: f32 = 260.0;
/// Entry points listed in the Go menu (all of them are reachable with ⌘E).
const MAX_ENTRY_MENU_ITEMS: usize = 25;
const APP_NAME: &str = "SrcWranglr";
const ERROR_COLOR: Color32 = Color32::from_rgb(0xE0, 0x6C, 0x6C);
const WARNING_COLOR: Color32 = Color32::from_rgb(0xD9, 0xA6, 0x4A);
/// How often the UI loop wakes to service an agent's queued writes while one
/// is connected or the in-app run is going, so notes, journal entries and
/// verdicts are applied within a fraction of a second rather than piling up
/// against their deadline when another pane is focused or the window is in
/// the background.
const AGENT_SERVICE_INTERVAL: std::time::Duration = std::time::Duration::from_millis(200);

enum Status {
    Info(String),
    Error(String),
}

/// A findings-panel pick, with its data owned so `self` can be mutated after.
enum FindingPickOwned {
    Show(Option<crate::model::SymbolId>, String, u32),
    Explore(crate::model::SymbolId),
    Emulate(crate::model::SymbolId),
    CheckWithAgent(crate::model::SymbolId),
}

pub struct SrcWranglrApp {
    project: Project,
    graph_view: GraphView,
    code_panel: CodePanel,
    palette: Palette,
    symbol_list: SymbolList,
    notebook: Notebook,
    /// The note being edited, if the editor is open.
    note_editor: Option<NoteEditor>,
    notes_panel: NotesPanel,
    /// Your dangerous-functions lists (global, and the project's).
    dangerous: DangerousLists,
    findings: Findings,
    findings_panel: FindingsPanel,
    /// External analyzers still running.
    tool_jobs: Vec<ToolJob>,
    /// A folder being chosen for a scoped tool run (semgrep on one subtree).
    tool_folder: Option<findings_actions::ToolFolderPick>,
    /// The finding being explained, if its view is open.
    finding_view: Option<FindingView>,
    lifetimes_view: Option<LifetimesView>,
    /// Your verdicts on findings.
    triage: crate::notes::triage::Triage,
    /// Why the verdicts file couldn't be read; verdicts are read-only then.
    triage_error: Option<String>,
    /// Whether the project's own verdicts and dangerous list are applied
    /// (yours, or ones you trusted), or only shown.
    are_project_files_trusted: bool,
    /// The dangerous-list entry being edited, if its editor is open.
    dangerous_editor: Option<dangerous_editor::DangerousEditor>,
    /// The Project Triage window.
    survey_view: SurveyView,
    /// The drafted fuzz harness, if its window is open.
    harness_view: Option<harness_view::HarnessView>,
    /// The Find More Like This window, while open.
    similar_view: Option<similar_view::SimilarView>,
    /// The Semgrep Rules window, while open.
    rules_view: Option<rules_view::RulesView>,
    /// The Cross References window, while open.
    xrefs_view: Option<xrefs_view::XrefsView>,
    /// The font the top bar is drawn in (from Settings).
    bar_font: fonts::BarFont,
    /// A SARIF report being picked or read, to import into Findings.
    sarif_import: Option<sarif_actions::SarifImport>,
    /// The Docs window, and the man pages read so far.
    docs: docs::Docs,
    /// The project's README, while its window is open.
    readme: Option<readme_view::ReadmeWindow>,
    /// Where the source pane sits; kept between launches.
    layout: Layout,
    /// Which functions outside input reaches, for the open project.
    reach: Reach,
    /// The trace shown in the Trace pane, if any.
    trace_panel: trace_panel::TracePanel,
    /// The open project's strings, each once with its places.
    strings_panel: strings_panel::StringsPanel,
    history_panel: history_panel::HistoryPanel,
    /// Look-alike code, and functions by behavior.
    matching_panel: matching_panel::MatchingPanel,
    /// Your settings (editor, tool folders, source colors).
    settings: settings::Settings,
    /// The Settings window, while it is open.
    settings_view: Option<settings_view::SettingsView>,
    /// A background analyzer install, while one runs.
    install_job: Option<tool_install::InstallJob>,
    /// The step-through emulator window, while it is open.
    emulate_view: Option<emulate_view::EmulateView>,
    /// Whether Help > About is showing.
    is_about_open: bool,
    /// Where you were in each project opened.
    sessions: session::Sessions,
    /// A session file's project and session, restored once that project
    /// is indexed (and dropped if another one opens instead).
    pending_session: Option<(PathBuf, session::Session)>,
    /// A session file's project, session and path, waiting for you to
    /// agree to index a folder you haven't opened before.
    session_to_confirm: Option<(PathBuf, session::Session, PathBuf)>,
    /// opencode and the untrusted folder a Start is waiting to confirm.
    start_to_confirm: Option<(PathBuf, PathBuf)>,
    /// The session file dialog, while it is open.
    session_dialog: Option<session_actions::SessionDialog>,
    /// The session file last opened or saved, and the project folder it
    /// is for: Save Session writes there without asking.
    session_file: Option<(PathBuf, PathBuf)>,
    /// An audit bundle file dialog, while one is open.
    bundle_dialog: Option<bundle_actions::BundleDialog>,
    /// A report "save as" dialog and the Markdown to write, while open.
    report_dialog: Option<report_actions::ReportDialog>,
    /// The Log window (SrcWranglr's own diagnostics), while open.
    log_view: Option<log_view::LogView>,
    /// The last error text mirrored into the log, so it isn't logged every
    /// frame while it stays in the status bar.
    logged_status: Option<String>,
    /// A bundle read, waiting for the user to import it.
    bundle_preview: Option<Box<bundle_actions::BundlePreview>>,
    /// The open project's TODO list.
    todos: crate::notes::todo::Todos,
    /// Why the TODO file couldn't be read; the list is read-only then.
    todos_error: Option<String>,
    todo_panel: todo_panel::TodoPanel,
    /// A run of the model loop inside SrcWranglr, if one is going.
    in_app_run: Option<in_app_agent::InAppRun>,
    /// Signature of the agent findings last merged in, so they are rebuilt
    /// only when the AAVR run's confirmed candidates change.
    agent_findings_key: Option<String>,
    /// The open project served to agents, and what they asked.
    agent: agent_bridge::AgentBridge,
    /// Set once an agent has made a call this session, so the UI loop keeps
    /// ticking to apply its writes in time — and stays idle for a plain
    /// code-reading session that never uses one.
    agent_active: bool,
    agent_panel: agent_panel::AgentPanel,
    /// The open project's journal, and why its file couldn't be read (it
    /// is read-only then).
    journal: crate::notes::journal::Journal,
    journal_error: Option<String>,
    /// The Open Project folder dialog, while it is open.
    open_dialog: Option<dialogs::PendingDialog<PathBuf>>,
    /// Project folders opened before; kept between launches.
    recent: RecentProjects,
    /// Whether a project (or the demo) is open; until then the start page
    /// shows.
    is_project_open: bool,
    job: Option<IndexJob>,
    status: Status,
    warnings: Vec<String>,
    is_warnings_open: bool,
    /// `--symbol` from the command line, focused once its project loads.
    pending_symbol: Option<String>,
    /// `--triage` from the command line: open Project Triage once loaded.
    is_triage_pending: bool,
}

impl SrcWranglrApp {
    /// The app, with the layout saved in `storage` from the last launch.
    pub fn new(
        ctx: &egui::Context,
        storage: Option<&dyn eframe::Storage>,
        options: LaunchOptions,
    ) -> Self {
        fonts::install(ctx);
        theme::install(ctx);
        let project = Project::empty();
        let status = Status::Info("Open a project folder to get started.".into());
        let notebook = Notebook::open(&project);
        let dangerous = DangerousLists::load(None, true);
        let findings = Findings::for_graph(&project.graph, dangerous.merged());
        let mut app = Self {
            dangerous,
            findings,
            findings_panel: FindingsPanel::default(),
            trace_panel: trace_panel::TracePanel::default(),
            strings_panel: strings_panel::StringsPanel::default(),
            history_panel: history_panel::HistoryPanel::default(),
            matching_panel: matching_panel::MatchingPanel::default(),
            settings: settings::Settings::default(),
            settings_view: None,
            install_job: None,
            emulate_view: None,
            is_about_open: false,
            sessions: session::Sessions::load(storage),
            pending_session: None,
            session_to_confirm: None,
            start_to_confirm: None,
            session_dialog: None,
            session_file: None,
            bundle_dialog: None,
            report_dialog: None,
            log_view: None,
            logged_status: None,
            bundle_preview: None,
            todos: Default::default(),
            todos_error: None,
            todo_panel: todo_panel::TodoPanel::default(),
            in_app_run: None,
            agent_findings_key: None,
            agent: agent_bridge::AgentBridge::default(),
            agent_active: false,
            agent_panel: agent_panel::AgentPanel::default(),
            journal: Default::default(),
            journal_error: None,
            tool_jobs: Vec::new(),
            tool_folder: None,
            finding_view: None,
            lifetimes_view: None,
            dangerous_editor: None,
            survey_view: SurveyView::default(),
            harness_view: None,
            similar_view: None,
            rules_view: None,
            xrefs_view: None,
            bar_font: fonts::BarFont::default(),
            sarif_import: None,
            docs: docs::Docs::default(),
            readme: None,
            layout: Layout::load(storage),
            reach: Reach::default(),
            open_dialog: None,
            recent: RecentProjects::load(storage),
            is_project_open: false,
            triage: Default::default(),
            triage_error: None,
            are_project_files_trusted: true,
            project,
            notebook,
            note_editor: None,
            notes_panel: NotesPanel::default(),
            graph_view: GraphView::default(),
            code_panel: CodePanel::default(),
            palette: Palette::default(),
            symbol_list: SymbolList::default(),
            job: None,
            status,
            warnings: Vec::new(),
            is_warnings_open: false,
            pending_symbol: options.symbol,
            is_triage_pending: options.triage,
        };
        app.graph_view.set_mode(options.view);
        app.load_settings();
        match options.project {
            Some(root) => app.start_indexing(root, ctx),
            // `--symbol` or `--triage` without a folder: look in the demo.
            None if app.pending_symbol.is_some() || app.is_triage_pending => app.open_demo(ctx),
            None => {}
        }
        app
    }

    /// Opens what the code panel shows in the user's editor.
    fn open_in_editor(&mut self) {
        let Some(root) = self.project.root.as_ref() else {
            self.status = Status::Info(
                "The demo's sources aren't on disk: open a project (⌘O) to use an editor.".into(),
            );
            return;
        };
        let selected = self.graph_view.selected();
        let Some(at) = self.code_panel.position(&self.project.graph, selected) else {
            self.status = Status::Info("Select a symbol to open its source.".into());
            return;
        };
        let joined = root.join(&at.file);
        // Absolute, so a relative root can't make the path look like an option.
        let path = std::path::absolute(&joined).unwrap_or(joined);
        let position = SourcePosition {
            path,
            line: at.line,
            column: at.column,
        };
        let search = self.settings.search_path();
        let setting = self.settings.editor.as_deref();
        self.status = match editor::open_in_editor(&position, setting, &search) {
            Ok(program) => Status::Info(format!("Opened {}:{} with {program}", at.file, at.line)),
            Err(error) => Status::Error(error),
        };
    }

    /// Selects `main` (or the next entry point, when repeated) and says
    /// which one it is in the status bar.
    fn go_to_entry_point(&mut self) {
        let graph = &self.project.graph;
        let Some(step) = self.graph_view.go_to_entry_point(graph) else {
            self.status = Status::Info(
                "No entry points found: no main(), and every function with calls is called.".into(),
            );
            return;
        };
        let name = graph
            .symbols
            .get(&step.id)
            .map_or("?", |s| s.qualified_name.as_str());
        let more = if step.count > 1 {
            " (again for the next)"
        } else {
            ""
        };
        self.status = Status::Info(format!(
            "Entry point {} of {}: {name}{more}",
            step.position + 1,
            step.count
        ));
    }
}

impl eframe::App for SrcWranglrApp {
    /// Keeps the layout for the next launch (eframe keeps the window's and
    /// the panes' sizes).
    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        self.layout.save(storage);
        self.recent.save(storage);
        self.remember_session();
        self.sessions.save(storage);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.poll_open_dialog(&ctx);
        self.poll_session_dialog(&ctx);
        self.poll_bundle_dialog();
        self.poll_report_dialog();
        self.poll_sarif_import(&ctx);
        self.poll_job(&ctx);
        self.poll_tool_jobs();
        self.poll_tool_folder(&ctx);
        self.poll_install();
        self.poll_history();
        self.poll_docs(&ctx);
        self.poll_agent(&ctx);
        self.poll_in_app(&ctx);
        // An agent's writes (notes, journal, verdicts) are applied here on the
        // UI thread, so once one is in use the loop must keep ticking to drain
        // them — not only while the Agent pane happens to be on screen. A
        // backgrounded window's cross-thread repaint isn't delivered reliably
        // on macOS, so a steady native timer services the queue in time. It
        // stays idle until an agent actually calls (agent_active), so a plain
        // code-reading session pays nothing.
        if (self.agent_active && self.is_serving_agents()) || self.in_app_run.is_some() {
            ctx.request_repaint_after(AGENT_SERVICE_INTERVAL);
        }
        self.sync_agent_findings();
        self.mirror_status_to_log();
        // Global shortcuts pause while the palette or a dialog is open.
        let is_dialog_open = self.note_editor.is_some()
            || self.finding_view.is_some()
            || self.lifetimes_view.is_some()
            || self.dangerous_editor.is_some()
            || self.settings_view.is_some()
            || self.session_to_confirm.is_some()
            || self.start_to_confirm.is_some()
            || self.bundle_preview.is_some();
        if !self.palette.is_open() && !is_dialog_open {
            self.handle_global_shortcuts(&ctx);
        }
        if !is_dialog_open {
            self.palette.handle_shortcuts(&ctx);
        }
        if let Some(command) = self.show_menu_bar(ui) {
            self.run_command(command, &ctx);
        }
        self.show_status_bar(ui);
        if self.is_project_open {
            self.show_project_panes(ui);
            // X over a name in the source took the key already.
            if !self.palette.is_open() && !is_dialog_open {
                self.handle_cross_reference_key(&ctx);
            }
        } else {
            self.show_start_page(ui, &ctx);
        }
        self.show_warnings_window(&ctx);
        self.show_note_editor(&ctx);
        self.show_finding_view(&ctx);
        self.show_lifetimes_view(&ctx);
        self.show_dangerous_editor(&ctx);
        self.show_settings_view(&ctx);
        self.show_emulate_view(&ctx);
        about::show(&ctx, &mut self.is_about_open);
        self.show_session_confirm(&ctx);
        self.show_start_confirm(&ctx);
        self.show_bundle_preview(&ctx);
        let survey = self
            .survey_view
            .show(&ctx, &self.project.name, &self.project.graph);
        match survey {
            Some(SurveyAction::GoTo { symbol, file, line }) => {
                self.go_to_place(symbol, &file, line);
            }
            Some(SurveyAction::Harness { symbol, file, line }) => {
                self.open_harness(symbol, &file, line);
            }
            None => {}
        }
        self.show_harness_view(&ctx);
        self.show_similar_view(&ctx);
        self.show_rules_view(&ctx);
        self.show_xrefs_view(&ctx);
        self.show_docs_window(&ctx);
        readme_view::show(&ctx, &mut self.readme, &self.project.name);
        self.show_log_view(&ctx);
        let notes = if self.palette.is_open() {
            self.note_candidates()
        } else {
            Vec::new()
        };
        let picked = self.palette.show(&ctx, &self.project, &notes);
        match picked {
            Some(Entry::Symbol(id)) => self.graph_view.select(id),
            Some(Entry::Command(command)) => self.run_command(command, &ctx),
            Some(Entry::Note(index)) => self.go_to_note_at(index),
            Some(Entry::LibraryFunction(index)) => self.cross_references_to_library_function(index),
            None => {}
        }
        if picked.is_some() {
            // The graph was drawn before the pick; show its effect now.
            ctx.request_repaint();
        }
    }
}

impl SrcWranglrApp {
    /// Explore a finding's function: select it in the graph and show its
    /// definition (the right-click **Explore** in the Findings panel).
    fn explore_from_finding(&mut self, id: crate::model::SymbolId) {
        match self.project.graph.symbols.get(&id) {
            Some(symbol) => {
                let (file, line) = (symbol.file.clone(), symbol.line);
                self.go_to_place(Some(id), &file, line);
            }
            None => self.graph_view.select(id),
        }
    }

    /// The symbol list, notes, findings, source and graph of the open project.
    fn show_project_panes(&mut self, ui: &mut egui::Ui) {
        self.show_symbol_list(ui);
        self.show_notes_panel(ui);
        self.show_todo_panel(ui);
        self.show_agent_panel(ui);
        let pick = self
            .findings_panel
            .show(
                ui,
                &self.findings,
                &self.project.graph,
                &self.reach,
                self.layout,
                self.history_panel.range(),
            )
            .map(|pick| match pick {
                findings_panel::FindingPick::Show(f) => {
                    FindingPickOwned::Show(f.symbol, f.file.clone(), f.line)
                }
                findings_panel::FindingPick::Explore(id) => FindingPickOwned::Explore(id),
                findings_panel::FindingPick::Emulate(id) => FindingPickOwned::Emulate(id),
                findings_panel::FindingPick::CheckWithAgent(id) => {
                    FindingPickOwned::CheckWithAgent(id)
                }
            });
        match pick {
            Some(FindingPickOwned::Show(symbol, file, line)) => {
                self.go_to_place(symbol, &file, line);
            }
            Some(FindingPickOwned::Explore(id)) => self.explore_from_finding(id),
            Some(FindingPickOwned::Emulate(id)) => {
                if let Some(symbol) = self.project.graph.symbols.get(&id) {
                    let action = code_panel::PanelAction::Emulate {
                        file: symbol.file.clone(),
                        line: symbol.line,
                    };
                    self.run_panel_action(action, ui.ctx());
                }
            }
            Some(FindingPickOwned::CheckWithAgent(id)) => {
                if let Some(symbol) = self.project.graph.symbols.get(&id) {
                    let (name, file, line) = (
                        symbol.qualified_name.clone(),
                        symbol.file.clone(),
                        symbol.line,
                    );
                    self.start_in_app_agent_for(&name, &file, line, ui.ctx());
                }
            }
            None => {}
        }
        self.show_strings_panel(ui);
        self.show_history_panel(ui);
        self.show_matching_panel(ui);
        self.show_trace_panel(ui);
        self.show_code_panel(ui);
        egui::CentralPanel::default().show(ui, |ui| {
            if self.layout.is_graph_shown {
                let notebook = &self.notebook;
                let badge_of = |id| {
                    notebook.mark(id).map(|m| Badge {
                        is_starred: m.is_starred,
                        has_text: m.has_text,
                    })
                };
                self.graph_view.show(ui, &self.project.graph, &badge_of);
            } else if self.layout.is_source_shown {
                // Graph hidden: the source fills the centre instead of
                // leaving it blank.
                self.show_code_contents(ui, pane_bar::Edge::Right);
            } else {
                ui.centered_and_justified(|ui| {
                    ui.weak("Graph and Source hidden — bring them back with the buttons in the menu bar.");
                });
            }
        });
    }

    /// The start page, until a project (or the demo) is open.
    fn show_start_page(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let open_keys = ctx.format_shortcut(&OPEN_SHORTCUT);
        let indexing = self.job.as_ref().map(|job| job.root().to_path_buf());
        let action = egui::CentralPanel::default()
            .show(ui, |ui| {
                welcome::show(ui, &self.recent, indexing.as_deref(), &open_keys)
            })
            .inner;
        if let Some(action) = action {
            self.handle_welcome(action, ctx);
        }
    }

    fn run_command(&mut self, command: Command, ctx: &egui::Context) {
        match command {
            Command::OpenProject => self.open_project_dialog(ctx),
            Command::OpenRecent(index) => {
                if let Some(root) = self.recent.paths().get(index).cloned() {
                    self.open_recent(root, ctx);
                }
            }
            Command::OpenDemo => self.open_demo(ctx),
            Command::Reindex => match self.project.root.clone() {
                Some(root) => self.start_indexing(root, ctx),
                None => {
                    self.status =
                        Status::Info("Nothing to re-index: open a project first (⌘O).".into())
                }
            },
            Command::Overview => self.graph_view.show_overview(),
            Command::GoToEntryPoint => self.go_to_entry_point(),
            Command::CrossReferences => self.cross_references_to_selected(),
            Command::OpenInEditor => self.open_in_editor(),
            Command::ToggleBookmark => {
                if let Some(target) = self.selected_target() {
                    self.toggle_bookmark(target);
                }
            }
            Command::TogglePane(pane) => self.toggle_pane(pane),
            Command::MarkDangerous => self.mark_selected_dangerous(),
            Command::TrustProject => self.trust_project_files(),
            Command::RunOnFolder(tool) => self.run_tool_on_folder(tool, ctx),
            Command::RunSemgrep => self.run_tool(analysis::tools::Tool::Semgrep, ctx),
            Command::SemgrepRules => self.open_rules_view(),
            Command::RunCppcheck => self.run_tool(analysis::tools::Tool::Cppcheck, ctx),
            Command::RunFlawfinder => self.run_tool(analysis::tools::Tool::Flawfinder, ctx),
            Command::RunCodeql => self.run_tool(analysis::tools::Tool::Codeql, ctx),
            Command::RunAllAnalyzers => self.run_all_analyzers(ctx),
            Command::ClearFindings => self.clear_findings(),
            Command::ImportSarif => self.import_sarif_dialog(ctx),
            Command::ReviewFindings => self.start_in_app_agent_for_unreviewed(ctx),
            Command::Settings => self.open_settings(),
            Command::SaveSession => self.save_session(ctx),
            Command::SaveSessionAs => self.save_session_dialog(ctx),
            Command::Journal => self.write_in_journal(),
            Command::OpenSession => self.open_session_dialog(ctx),
            Command::ExportBundle => self.export_bundle_dialog(ctx),
            Command::ImportBundle => self.import_bundle_dialog(ctx),
            Command::GenerateReport => self.generate_report_dialog(ctx),
            Command::ShowReadme => {
                let root = self.project.root.clone();
                self.readme = Some(readme_view::ReadmeWindow::open(root, ctx));
            }
            Command::ShowLog => self.open_log(),
            Command::About => self.is_about_open = true,
            Command::EditNote => {
                if let Some(target) = self.selected_target() {
                    self.edit_note(target);
                }
            }
            Command::Back => self.graph_view.back(),
            Command::Fit => self.graph_view.fit(),
            Command::TrailView => self.graph_view.set_mode(ViewMode::Trail),
            Command::CallHierarchy => self.graph_view.set_mode(ViewMode::CallHierarchy),
            Command::Triage(tab) => {
                let root = self.project.root.clone();
                self.survey_view.open(
                    tab,
                    &self.project.graph,
                    self.findings.all(),
                    root.as_deref(),
                    ctx,
                );
            }
            Command::SwapSourcePane => {
                self.layout = self.layout.swapped();
                let place = match self.layout.source {
                    SourcePlacement::Below => "below",
                    SourcePlacement::Beside => "beside",
                };
                self.status = Status::Info(format!("Source pane moved {place} the graph."));
            }
            Command::ResetLayout => {
                self.layout = self.layout.reset();
                // Side panes go back to closed (their startup state), and the
                // SrcWranglr-owned widths back to default, so a pane stuck open
                // at a bad size — which the generation bump alone can't fix,
                // since these widths live outside egui — is always recoverable.
                self.notes_panel.set_open(false);
                self.notes_panel.reset_width();
                self.agent_panel.set_open(false);
                self.agent_panel.reset_width();
                self.todo_panel.set_open(false);
                self.findings_panel.set_open(false);
                self.strings_panel.set_open(false);
                self.history_panel.set_open(false);
                self.matching_panel.set_open(false);
                self.trace_panel.set_open(false);
                ctx.memory_mut(egui::Memory::reset_areas);
                self.status = Status::Info(
                    "Layout reset: panes and windows are back where they start.".into(),
                );
            }
            Command::Quit => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
        }
    }

    fn show_status_bar(&mut self, ui: &mut egui::Ui) {
        egui::Panel::bottom("status_bar").show(ui, |ui| {
            ui.horizontal(|ui| match &self.job {
                Some(job) => {
                    let progress = job.progress();
                    let fraction = if progress.total == 0 {
                        0.0
                    } else {
                        progress.done as f32 / progress.total as f32
                    };
                    ui.spinner();
                    ui.label(format!("Indexing {}", job.root().display()));
                    ui.add(
                        egui::ProgressBar::new(fraction)
                            .desired_width(200.0)
                            .text(format!("{}/{}", progress.done, progress.total)),
                    );
                    if ui.button("Cancel").clicked() {
                        job.cancel();
                    }
                }
                None => {
                    if let Some(job) = self.tool_jobs.first() {
                        ui.spinner();
                        ui.label(visible::one_line(&job.status_line(&self.project.name)));
                        ui.separator();
                    }
                    match &self.status {
                        // Tools' errors may quote the project's files.
                        Status::Info(text) => ui.label(visible::one_line(text)),
                        Status::Error(text) => {
                            ui.label(RichText::new(visible::one_line(text)).color(ERROR_COLOR))
                        }
                    };
                    if !self.warnings.is_empty() {
                        let label = RichText::new(format!("⚠ {} warning(s)", self.warnings.len()))
                            .color(WARNING_COLOR);
                        if ui.link(label).clicked() {
                            self.is_warnings_open = !self.is_warnings_open;
                        }
                    }
                }
            });
        });
    }

    /// The symbol list, sliding in and out at the left.
    fn show_symbol_list(&mut self, ui: &mut egui::Ui) {
        let mut is_shown = self.layout.is_symbols_shown;
        let shown = egui::Panel::left(self.layout.pane_id("symbol_list"))
            .resizable(true)
            .default_size(SYMBOL_LIST_WIDTH)
            .show_collapsible(ui, &mut is_shown, |ui| {
                let selected = self.graph_view.selected();
                self.symbol_list
                    .show(ui, &self.project, selected, &self.notebook)
            });
        // Dragged shut, or hidden from its arrow.
        let action = shown.and_then(|shown| shown.inner);
        let is_hidden = !is_shown || action == Some(SymbolListAction::Hide);
        self.layout = self.layout.with_symbols_shown(!is_hidden);
        match action {
            Some(SymbolListAction::Select(id)) => self.graph_view.select(id),
            Some(SymbolListAction::ShowDocs(id)) => self.show_symbol_docs(id),
            Some(SymbolListAction::FindLike(id)) => self.find_code_like(id, ui.ctx()),
            Some(SymbolListAction::Lifetimes(id)) => self.show_lifetimes_for(id),
            Some(SymbolListAction::CheckWithAgent(id)) => {
                if let Some(symbol) = self.project.graph.symbols.get(&id) {
                    let (name, file, line) = (
                        symbol.qualified_name.clone(),
                        symbol.file.clone(),
                        symbol.line,
                    );
                    self.start_in_app_agent_for(&name, &file, line, ui.ctx());
                }
            }
            Some(SymbolListAction::Emulate(id)) => {
                if let Some(symbol) = self.project.graph.symbols.get(&id) {
                    let action = code_panel::PanelAction::Emulate {
                        file: symbol.file.clone(),
                        line: symbol.line,
                    };
                    self.run_panel_action(action, ui.ctx());
                }
            }
            Some(SymbolListAction::Hide) | None => {}
        }
    }

    /// Opens the pointer-lifetime matrix for the function `id`.
    fn show_lifetimes_for(&mut self, id: crate::model::SymbolId) {
        let graph = &self.project.graph;
        let Some(func) = graph.functions.iter().find(|f| f.symbol == id) else {
            self.status = Status::Info("That isn't a function defined in this project.".into());
            return;
        };
        let file = func.file.clone();
        let line = func.line;
        let name = graph
            .symbols
            .get(&id)
            .map_or_else(String::new, |s| s.qualified_name.clone());
        match analysis::memory::lifetimes(graph, &file, line) {
            Some(lifetimes) => {
                self.lifetimes_view = Some(LifetimesView::new(name, id, file, lifetimes));
            }
            None => self.status = Status::Info(format!("{name} frees no pointers.")),
        }
    }

    fn show_lifetimes_view(&mut self, ctx: &egui::Context) {
        let outcome = match self.lifetimes_view.as_mut() {
            Some(view) => view.show(ctx),
            None => return,
        };
        match outcome {
            LifetimesOutcome::Open => {}
            LifetimesOutcome::Closed => self.lifetimes_view = None,
            LifetimesOutcome::Reveal { symbol, file, line } => {
                self.go_to_place(Some(symbol), &file, line);
            }
        }
    }

    fn show_warnings_window(&mut self, ctx: &egui::Context) {
        let mut is_open = self.is_warnings_open;
        egui::Window::new("Indexing warnings")
            .open(&mut is_open)
            .default_width(520.0)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .max_height(320.0)
                    .show(ui, |ui| {
                        for warning in &self.warnings {
                            ui.label(warning);
                        }
                    });
            });
        self.is_warnings_open = is_open;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn demo_app() -> (SrcWranglrApp, egui::Context) {
        let ctx = egui::Context::default();
        let mut app = SrcWranglrApp::new(&ctx, None, LaunchOptions::default());
        app.open_demo(&ctx);
        (app, ctx)
    }

    #[test]
    fn the_source_pane_can_be_swapped_and_the_layout_reset() {
        let (mut app, ctx) = demo_app();
        app.run_command(Command::SwapSourcePane, &ctx);
        assert_eq!(app.layout.source, SourcePlacement::Below);
        let before_reset = app.layout;
        app.run_command(Command::ResetLayout, &ctx);
        assert_eq!(app.layout.source, SourcePlacement::Beside);
        assert_ne!(app.layout.generation, before_reset.generation);
    }

    fn status_text(app: &SrcWranglrApp) -> &str {
        match &app.status {
            Status::Info(text) | Status::Error(text) => text,
        }
    }

    #[test]
    fn the_triage_command_opens_the_triage_window() {
        let (mut app, ctx) = demo_app();
        assert!(!app.survey_view.is_open());
        app.run_command(Command::Triage(SurveyTab::Binaries), &ctx);
        assert!(app.survey_view.is_open());
    }

    #[test]
    fn go_to_entry_point_selects_main_and_says_so() {
        let (mut app, ctx) = demo_app();
        app.run_command(Command::GoToEntryPoint, &ctx);
        let main = app.project.find("main");
        assert!(main.is_some());
        assert_eq!(app.graph_view.selected(), main);
        assert!(status_text(&app).contains("main"), "{}", status_text(&app));
    }

    #[test]
    fn open_in_editor_explains_that_the_demo_is_not_on_disk() {
        let (mut app, ctx) = demo_app();
        app.run_command(Command::GoToEntryPoint, &ctx);
        app.run_command(Command::OpenInEditor, &ctx);
        assert!(status_text(&app).contains("aren't on disk"));
    }

    #[test]
    fn open_in_editor_without_a_selection_asks_for_one() {
        let (mut app, ctx) = demo_app();
        app.project.root = Some(PathBuf::from("/nonexistent"));
        app.run_command(Command::OpenInEditor, &ctx);
        assert!(status_text(&app).contains("Select a symbol"));
    }

    #[test]
    fn go_to_entry_point_without_entry_points_reports_it() {
        let (mut app, ctx) = demo_app();
        app.project = Project::empty();
        app.run_command(Command::GoToEntryPoint, &ctx);
        assert_eq!(app.graph_view.selected(), None);
        assert!(status_text(&app).contains("No entry points"));
    }
}
