//! The Notes pane on the right. Its Notes & Bookmarks tab lists every
//! note of the project, newest first, filterable (click one to go there);
//! its Journal tab is the project's free-form audit log.

use super::layout::Layout;
use egui::RichText;

use super::journal_view::{JournalAction, JournalContext, JournalView};
use super::notebook::Notebook;
use super::notes_actions::target_label;
use super::pane_bar::{self, Edge};
use crate::notes::store::{NOTES_DIR, NOTES_FILE};
use crate::notes::{Note, NoteTarget, Notes};

const DEFAULT_WIDTH: f32 = 280.0;
/// The narrowest the pane can be dragged, and the floor it recovers to.
/// `owned_right_pane` owns the pane's width, so a long Journal entry wraps to
/// the pane instead of ballooning it across the window; this is just the lower
/// bound on that owned width. Kept just under `DEFAULT_WIDTH`.
const MIN_WIDTH: f32 = 260.0;
const ERROR_COLOR: egui::Color32 = egui::Color32::from_rgb(0xE0, 0x6C, 0x6C);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NotesFilter {
    #[default]
    All,
    Bookmarks,
    WithText,
}

impl NotesFilter {
    const ALL: [NotesFilter; 3] = [
        NotesFilter::All,
        NotesFilter::Bookmarks,
        NotesFilter::WithText,
    ];

    fn label(self) -> &'static str {
        match self {
            NotesFilter::All => "All",
            NotesFilter::Bookmarks => "Bookmarks",
            NotesFilter::WithText => "Notes",
        }
    }

    fn accepts(self, note: &Note) -> bool {
        match self {
            NotesFilter::All => true,
            NotesFilter::Bookmarks => note.is_starred,
            NotesFilter::WithText => !note.text.is_empty(),
        }
    }
}

/// What the user picked in the panel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotesPanelAction {
    GoTo(NoteTarget),
    Edit(NoteTarget),
    Journal(JournalAction),
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum NotesTab {
    #[default]
    Notes,
    Journal,
}

pub struct NotesPanel {
    is_open: bool,
    tab: NotesTab,
    filter: NotesFilter,
    query: String,
    journal: JournalView,
    /// The pane's width, owned by SrcWranglr rather than egui so a long
    /// Journal entry wraps to the pane instead of ballooning it (see
    /// `pane_bar::owned_right_pane`).
    width: f32,
}

impl Default for NotesPanel {
    fn default() -> Self {
        Self {
            is_open: false,
            tab: NotesTab::default(),
            filter: NotesFilter::default(),
            query: String::new(),
            journal: JournalView::default(),
            width: DEFAULT_WIDTH,
        }
    }
}

impl NotesPanel {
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

    /// Opens the pane on the Journal tab, ready to write in.
    pub fn open_journal(&mut self) {
        self.is_open = true;
        self.tab = NotesTab::Journal;
        self.journal.focus_draft();
    }

    pub fn journal_view(&mut self) -> &mut JournalView {
        &mut self.journal
    }

    /// Forgets what was being written for the last project.
    pub fn reset_journal(&mut self) {
        self.journal = JournalView::default();
    }

    /// Draws the panel (while open, sliding in and out) at the right of
    /// `ui`.
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        notebook: &Notebook,
        journal: &JournalContext,
        layout: Layout,
    ) -> Option<NotesPanelAction> {
        let mut is_open = self.is_open;
        let mut width = self.width;
        let shown = pane_bar::owned_right_pane(
            ui,
            layout.pane_id("notes_panel"),
            &mut width,
            MIN_WIDTH,
            &mut is_open,
            |ui| self.contents(ui, notebook, journal),
        );
        self.width = width;
        // Shut by dragging, or by its hide arrow.
        self.is_open = is_open && self.is_open;
        shown.and_then(|shown| shown.inner)
    }

    fn contents(
        &mut self,
        ui: &mut egui::Ui,
        notebook: &Notebook,
        journal: &JournalContext,
    ) -> Option<NotesPanelAction> {
        let title = match self.tab {
            NotesTab::Notes => format!("Notes & Bookmarks ({})", notebook.notes().len()),
            NotesTab::Journal => format!("Journal ({})", journal.journal.entries().len()),
        };
        if pane_bar::heading(ui, title, Edge::Right) {
            self.is_open = false;
        }
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.tab, NotesTab::Notes, "Notes & Bookmarks");
            ui.selectable_value(&mut self.tab, NotesTab::Journal, "Journal")
                .on_hover_text("A log of your audit: what you did, theories, what to try next");
        });
        ui.separator();
        match self.tab {
            NotesTab::Notes => self.notes(ui, notebook),
            NotesTab::Journal => self
                .journal
                .show(ui, journal)
                .map(NotesPanelAction::Journal),
        }
    }

    fn notes(&mut self, ui: &mut egui::Ui, notebook: &Notebook) -> Option<NotesPanelAction> {
        storage_line(ui, notebook);
        ui.horizontal(|ui| {
            for filter in NotesFilter::ALL {
                ui.selectable_value(&mut self.filter, filter, filter.label());
            }
        });
        let search = egui::TextEdit::singleline(&mut self.query)
            .hint_text("Search notes…")
            .desired_width(f32::INFINITY);
        ui.add(search);
        ui.separator();
        let notes = listed(notebook.notes(), self.filter, &self.query);
        if notes.is_empty() {
            ui.weak(empty_hint(notebook.notes().is_empty()));
            return None;
        }
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                notes.iter().filter_map(|note| note_row(ui, note)).last()
            })
            .inner
    }
}

/// Where the notes are kept, or why they can't be saved.
fn storage_line(ui: &mut egui::Ui, notebook: &Notebook) {
    match notebook.load_error() {
        Some(error) => {
            ui.label(RichText::new(format!("Read-only: {error}")).color(ERROR_COLOR));
        }
        None if notebook.is_saved_to_disk() => {
            ui.weak(format!("Saved in {NOTES_DIR}/{NOTES_FILE}"));
        }
        None => {
            ui.weak("Demo project: notes aren't saved");
        }
    }
}

fn empty_hint(has_no_notes: bool) -> &'static str {
    if has_no_notes {
        "No notes yet. Use ☆ or Note… above the code, or right-click a line."
    } else {
        "No matching notes."
    }
}

/// One note: its target (click to go there), its text, and an Edit button.
fn note_row(ui: &mut egui::Ui, note: &Note) -> Option<NotesPanelAction> {
    let star = if note.is_starred { "★ " } else { "" };
    let mut action = None;
    ui.horizontal(|ui| {
        let target =
            ui.link(RichText::new(format!("{star}{}", target_label(&note.target))).monospace());
        if target.on_hover_text("Go there").clicked() {
            action = Some(NotesPanelAction::GoTo(note.target.clone()));
        }
        if ui.small_button("Edit").clicked() {
            action = Some(NotesPanelAction::Edit(note.target.clone()));
        }
    });
    if !note.text.is_empty() {
        ui.add(egui::Label::new(&note.text).wrap());
    }
    ui.separator();
    action
}

/// The notes `filter` and `query` (case-insensitive, on the target and
/// text) select, most recently changed first.
pub fn listed<'a>(notes: &'a Notes, filter: NotesFilter, query: &str) -> Vec<&'a Note> {
    let needle = query.trim().to_lowercase();
    let matches = |note: &Note| {
        needle.is_empty()
            || target_label(&note.target).to_lowercase().contains(&needle)
            || note.text.to_lowercase().contains(&needle)
    };
    let mut listed: Vec<&Note> = notes
        .iter()
        .filter(|n| filter.accepts(n) && matches(n))
        .collect();
    listed.sort_by_key(|n| std::cmp::Reverse(n.updated));
    listed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notes() -> Notes {
        let mut notes = Notes::default();
        notes.set(NoteTarget::Symbol("a::parse".into()), "", true, None, 1);
        notes.set(
            NoteTarget::Line {
                file: "net.c".into(),
                line: 40,
            },
            "Length from the packet, unchecked",
            false,
            None,
            3,
        );
        notes.set(
            NoteTarget::Symbol("b::Close".into()),
            "double free?",
            true,
            None,
            2,
        );
        notes
    }

    fn labels(listed: &[&Note]) -> Vec<String> {
        listed.iter().map(|n| target_label(&n.target)).collect()
    }

    #[test]
    fn lists_newest_first() {
        let notes = notes();
        assert_eq!(
            labels(&listed(&notes, NotesFilter::All, "")),
            ["net.c:40", "b::Close", "a::parse"]
        );
    }

    #[test]
    fn filters_bookmarks_and_notes_with_text() {
        let notes = notes();
        assert_eq!(
            labels(&listed(&notes, NotesFilter::Bookmarks, "")),
            ["b::Close", "a::parse"]
        );
        assert_eq!(
            labels(&listed(&notes, NotesFilter::WithText, "")),
            ["net.c:40", "b::Close"]
        );
    }

    #[test]
    fn query_matches_target_or_text_ignoring_case() {
        let notes = notes();
        assert_eq!(
            labels(&listed(&notes, NotesFilter::All, "PACKET")),
            ["net.c:40"]
        );
        assert_eq!(
            labels(&listed(&notes, NotesFilter::All, " parse ")),
            ["a::parse"]
        );
        assert!(listed(&notes, NotesFilter::Bookmarks, "packet").is_empty());
    }
}

#[cfg(test)]
mod resize_tests {
    use egui::{pos2, vec2};

    use super::*;
    use crate::app::project::Project;
    use crate::notes::journal::Journal;

    struct S {
        panel: NotesPanel,
        notebook: Notebook,
        journal: Journal,
        central_avail: f32,
    }

    /// Drags the Notes pane's left edge inward to widen it, and reports the
    /// central space left before and after (less space = a wider pane).
    fn widen_notes() -> (f32, f32) {
        let project = Project::demo().expect("demo");
        let mut panel = NotesPanel::default();
        panel.set_open(true);
        let mut harness = crate::app::fonts::test_harness()
            .with_size(vec2(800.0, 600.0))
            .with_accessibility_check(false)
            .build_ui_state(
                |ui, s: &mut S| {
                    let context = JournalContext {
                        journal: &s.journal,
                        here: None,
                        storage: Ok("in memory"),
                        now: 0,
                    };
                    s.panel.show(ui, &s.notebook, &context, Layout::default());
                    s.central_avail = ui.available_width();
                },
                S {
                    panel,
                    notebook: Notebook::open(&project),
                    journal: Journal::default(),
                    central_avail: 0.0,
                },
            );
        let settle = |h: &mut egui_kittest::Harness<S>| (0..40).for_each(|_| h.step());
        settle(&mut harness);
        let before = harness.state().central_avail;
        // The 280-wide pane sits at the right; its handle is near x=520.
        harness.drag_at(pos2(520.0, 300.0));
        harness.step();
        harness.hover_at(pos2(470.0, 300.0));
        harness.step();
        harness.hover_at(pos2(420.0, 300.0));
        harness.step();
        harness.drop_at(pos2(420.0, 300.0));
        settle(&mut harness);
        (before, harness.state().central_avail)
    }

    #[test]
    fn dragging_the_edge_widens_the_pane_and_it_sticks() {
        let (before, after) = widen_notes();
        assert!(
            after < before - 40.0,
            "the pane should stay wider after release: central space {before} -> {after}"
        );
    }

    fn widen_journal(with_entry: bool) -> (f32, f32) {
        let project = Project::demo().expect("demo");
        let mut panel = NotesPanel::default();
        panel.set_open(true);
        panel.open_journal();
        let mut journal = Journal::default();
        if with_entry {
            journal = journal
                .with_added(crate::notes::journal::Entry::new(
                    "looked at parse_header",
                    None,
                    0,
                ))
                .expect("added");
        }
        let mut harness = crate::app::fonts::test_harness()
            .with_size(vec2(800.0, 600.0))
            .with_accessibility_check(false)
            .build_ui_state(
                |ui, s: &mut S| {
                    let context = JournalContext {
                        journal: &s.journal,
                        here: None,
                        storage: Ok("in memory"),
                        now: 0,
                    };
                    s.panel.show(ui, &s.notebook, &context, Layout::default());
                    s.central_avail = ui.available_width();
                },
                S {
                    panel,
                    notebook: Notebook::open(&project),
                    journal,
                    central_avail: 0.0,
                },
            );
        let settle = |h: &mut egui_kittest::Harness<S>| (0..40).for_each(|_| h.step());
        settle(&mut harness);
        let before = harness.state().central_avail;
        harness.drag_at(pos2(520.0, 300.0));
        harness.step();
        harness.hover_at(pos2(470.0, 300.0));
        harness.step();
        harness.hover_at(pos2(420.0, 300.0));
        harness.step();
        harness.drop_at(pos2(420.0, 300.0));
        settle(&mut harness);
        (before, harness.state().central_avail)
    }

    /// Long entries full of unbreakable path/crash-id tokens must not widen
    /// the content-sized pane. Before the Markdown wrapped such tokens, one
    /// over-wide line made the pane snap to the content and balloon across the
    /// window; the pane must instead hold its width and stay put.
    #[test]
    fn the_journal_tab_does_not_balloon_the_pane() {
        let project = Project::demo().expect("demo");
        let mut panel = NotesPanel::default();
        panel.set_open(true);
        panel.open_journal();
        let longs = [
            "Confirmed the SDP out-of-bounds read in `rtp.c:313` (stream peek, no NUL sentinel). Artifacts: `.aavr/crashes/sdp-oob-196/`, `.aavr/crashes/docker-easy/{crash-4b8b8c1e,sdp2-oob-196}`.",
            "AV1 sequence header 45, parseAttributes 45, ParseFlacPicture 40, config_StringUnescape 40, json_unescape 36 with a reachability blocker. Verified real callers for each.",
        ];
        let journal = (0..10).fold(Journal::default(), |j, i| {
            j.with_added(crate::notes::journal::Entry::new(
                longs[i % longs.len()],
                None,
                i as u64,
            ))
            .expect("added")
        });
        let mut harness = crate::app::fonts::test_harness()
            .with_size(vec2(900.0, 600.0))
            .with_accessibility_check(false)
            .build_ui_state(
                |ui, s: &mut S| {
                    let context = JournalContext {
                        journal: &s.journal,
                        here: None,
                        storage: Ok("in memory"),
                        now: 0,
                    };
                    s.panel.show(ui, &s.notebook, &context, Layout::default());
                    s.central_avail = ui.available_width();
                },
                S {
                    panel,
                    notebook: Notebook::open(&project),
                    journal,
                    central_avail: 0.0,
                },
            );
        (0..30).for_each(|_| harness.step());
        let central = harness.state().central_avail;
        // The pane holds near its ~280px default, leaving most of the 900px
        // window as central space. A ballooned pane would shrink this toward 0.
        assert!(
            central > 500.0,
            "the Journal tab ballooned the pane: only {central} central of 900"
        );
    }

    /// The user's live bug: hitting the Journal tab makes the whole pane
    /// disappear. The balloon test above only checks the pane is *narrow*,
    /// which also holds when it has vanished — so assert the heading renders.
    #[test]
    fn the_journal_tab_renders_the_pane() {
        use egui_kittest::kittest::Queryable;
        let project = Project::demo().expect("demo");
        let mut panel = NotesPanel::default();
        panel.set_open(true);
        panel.open_journal();
        let longs = [
            "Confirmed the SDP out-of-bounds read in `rtp.c:313` (stream peek, no NUL sentinel). Artifacts: `.aavr/crashes/sdp-oob-196/`, `.aavr/crashes/docker-easy/{crash-4b8b8c1e,sdp2-oob-196}`.",
            "AV1 sequence header 45, parseAttributes 45, ParseFlacPicture 40, config_StringUnescape 40, json_unescape 36 with a reachability blocker.",
        ];
        let journal = (0..8).fold(Journal::default(), |j, i| {
            j.with_added(crate::notes::journal::Entry::new(
                longs[i % longs.len()],
                None,
                i as u64,
            ))
            .expect("added")
        });
        let mut harness = crate::app::fonts::test_harness()
            .with_size(vec2(900.0, 600.0))
            .with_accessibility_check(false)
            .build_ui_state(
                |ui, s: &mut S| {
                    let context = JournalContext {
                        journal: &s.journal,
                        here: None,
                        storage: Ok("in memory"),
                        now: 0,
                    };
                    s.panel.show(ui, &s.notebook, &context, Layout::default());
                },
                S {
                    panel,
                    notebook: Notebook::open(&project),
                    journal,
                    central_avail: 0.0,
                },
            );
        (0..40).for_each(|_| harness.step());
        assert!(
            harness.query_by_label_contains("Journal (").is_some(),
            "the Journal tab made the pane disappear"
        );
    }

    /// The user's live bug: a width the Notes pane had ballooned to in a past
    /// session was persisted by egui, so on the next launch the pane reopened
    /// stretched across the window and never came back — the floored pin could
    /// not recover a width egui itself kept reloading. Owning the width,
    /// SrcWranglr forgets egui's stored size, so the pane returns to its own.
    #[test]
    fn a_stale_ballooned_width_does_not_stick() {
        struct B {
            panel: NotesPanel,
            notebook: Notebook,
            journal: Journal,
            central_avail: f32,
            seeded: bool,
        }
        let project = Project::demo().expect("demo");
        let mut panel = NotesPanel::default();
        panel.set_open(true);
        panel.open_journal();
        let mut harness = crate::app::fonts::test_harness()
            .with_size(vec2(900.0, 600.0))
            .with_accessibility_check(false)
            .build_ui_state(
                |ui, b: &mut B| {
                    if !b.seeded {
                        // The id egui keys the pane's stored width under: seed
                        // it with a window-wide balloon, as a past session's
                        // persisted state would.
                        let id = ui
                            .scope_id()
                            .with_salt(egui::IdSalt::new(Layout::default().pane_id("notes_panel")));
                        let ballooned =
                            egui::Rect::from_min_size(pos2(80.0, 0.0), vec2(820.0, 600.0));
                        ui.data_mut(|d| {
                            d.insert_persisted(
                                id,
                                egui::PanelState {
                                    outer_rect: ballooned,
                                },
                            )
                        });
                        b.seeded = true;
                    }
                    let context = JournalContext {
                        journal: &b.journal,
                        here: None,
                        storage: Ok("in memory"),
                        now: 0,
                    };
                    b.panel.show(ui, &b.notebook, &context, Layout::default());
                    b.central_avail = ui.available_width();
                },
                B {
                    panel,
                    notebook: Notebook::open(&project),
                    journal: Journal::default(),
                    central_avail: 0.0,
                    seeded: false,
                },
            );
        (0..8).for_each(|_| harness.step());
        let pane = 900.0 - harness.state().central_avail;
        assert!(
            pane < 500.0,
            "the Notes pane kept a stale ballooned width: {pane}px of a 900px window"
        );
    }

    /// Does the pane still render if its owned `width` got stuck at a bad
    /// value (what a wild resize drag could leave, and what Reset Layout does
    /// NOT clear)? Each case must still show the heading.
    #[test]
    fn a_bad_stuck_width_still_renders_the_pane() {
        use egui_kittest::kittest::Queryable;
        for bad in [f32::NAN, f32::INFINITY, 0.0, -50.0, 1.0e9, 50_000.0] {
            let project = Project::demo().expect("demo");
            let mut panel = NotesPanel::default();
            panel.set_open(true);
            panel.width = bad;
            let mut harness = crate::app::fonts::test_harness()
                .with_size(vec2(900.0, 600.0))
                .with_accessibility_check(false)
                .build_ui_state(
                    |ui, s: &mut S| {
                        let context = JournalContext {
                            journal: &s.journal,
                            here: None,
                            storage: Ok("in memory"),
                            now: 0,
                        };
                        s.panel.show(ui, &s.notebook, &context, Layout::default());
                    },
                    S {
                        panel,
                        notebook: Notebook::open(&project),
                        journal: Journal::default(),
                        central_avail: 0.0,
                    },
                );
            (0..40).for_each(|_| harness.step());
            assert!(
                harness
                    .query_by_label_contains("Notes & Bookmarks (")
                    .is_some(),
                "the Notes pane did not render with a stuck width of {bad}"
            );
        }
    }

    /// Repro: with a stale ballooned PanelState persisted (as app.ron would
    /// hold from a past session), does the pane actually render its contents?
    #[test]
    fn a_stale_ballooned_width_still_renders_the_pane() {
        use egui_kittest::kittest::Queryable;
        struct B {
            panel: NotesPanel,
            notebook: Notebook,
            journal: Journal,
            seeded: bool,
        }
        let project = Project::demo().expect("demo");
        let mut panel = NotesPanel::default();
        panel.set_open(true);
        let mut harness = crate::app::fonts::test_harness()
            .with_size(vec2(900.0, 600.0))
            .with_accessibility_check(false)
            .build_ui_state(
                |ui, b: &mut B| {
                    if !b.seeded {
                        let id = ui
                            .scope_id()
                            .with_salt(egui::IdSalt::new(Layout::default().pane_id("notes_panel")));
                        let ballooned =
                            egui::Rect::from_min_size(pos2(80.0, 0.0), vec2(820.0, 600.0));
                        ui.data_mut(|d| {
                            d.insert_persisted(
                                id,
                                egui::PanelState {
                                    outer_rect: ballooned,
                                },
                            )
                        });
                        b.seeded = true;
                    }
                    let context = JournalContext {
                        journal: &b.journal,
                        here: None,
                        storage: Ok("in memory"),
                        now: 0,
                    };
                    b.panel.show(ui, &b.notebook, &context, Layout::default());
                },
                B {
                    panel,
                    notebook: Notebook::open(&project),
                    journal: Journal::default(),
                    seeded: false,
                },
            );
        (0..40).for_each(|_| harness.step());
        assert!(
            harness
                .query_by_label_contains("Notes & Bookmarks (")
                .is_some(),
            "the Notes pane did not render with a stale ballooned PanelState"
        );
    }

    #[test]
    fn the_journal_tab_resizes_and_sticks() {
        let (before, after) = widen_journal(true);
        assert!(
            after < before - 40.0,
            "the Journal tab should stay wider after release: central space {before} -> {after}"
        );
    }

    /// The reported "Notes Journal snaps shut and won't reopen": once the
    /// pane is squeezed narrow (a transient — a small window, a crowded
    /// layout, a stale persisted size from an older build), the full-width
    /// pin re-pinned the content to that narrow width every frame, so the
    /// pane could never grow back when the room returned. It must recover.
    #[test]
    fn the_journal_tab_recovers_after_being_squeezed() {
        let project = Project::demo().expect("demo");
        let mut panel = NotesPanel::default();
        panel.set_open(true);
        panel.open_journal();
        let journal = (0..6).fold(Journal::default(), |j, i| {
            j.with_added(crate::notes::journal::Entry::new("ok", None, i as u64))
                .expect("added")
        });
        let mut harness = crate::app::fonts::test_harness()
            .with_size(vec2(900.0, 600.0))
            .with_accessibility_check(false)
            .build_ui_state(
                |ui, s: &mut S| {
                    let context = JournalContext {
                        journal: &s.journal,
                        here: None,
                        storage: Ok("in memory"),
                        now: 0,
                    };
                    s.panel.show(ui, &s.notebook, &context, Layout::default());
                    s.central_avail = ui.available_width();
                },
                S {
                    panel,
                    notebook: Notebook::open(&project),
                    journal,
                    central_avail: 0.0,
                },
            );
        let settle = |h: &mut egui_kittest::Harness<S>| (0..40).for_each(|_| h.step());
        settle(&mut harness);
        // Squeeze the window down so the pane is pinned narrow, then give the
        // room back. The short entries here can't widen the pane themselves,
        // so before the floor the pane stayed at its content/tabs width and
        // never returned to the default.
        harness.set_size(vec2(120.0, 600.0));
        settle(&mut harness);
        harness.set_size(vec2(900.0, 600.0));
        settle(&mut harness);
        let pane = 900.0 - harness.state().central_avail;
        assert!(
            pane >= MIN_WIDTH,
            "the Journal pane stayed shut after the squeeze: only {pane}px wide (min {MIN_WIDTH})"
        );
    }
}
