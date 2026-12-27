use std::path::PathBuf;

use rspice::analysis::{self, Analyses, AnalysisKind, SweepType};
use rspice::models::ModelStore;
use rspice::netlist::{Validation, directives, generate_with};
use rspice::project::{Baseline, Project, Settings};
use rspice::sim::{RawFile, SimHandle, SimStatus};

use crate::editor::{Editor, OpAnnotations};
use crate::format;
use crate::models_window::ModelsWindow;
use crate::multiline;

const ERROR_COLOR: egui::Color32 = egui::Color32::from_rgb(235, 90, 90);

/// Bundled example projects, embedded so they work from any install.
struct Example {
    name: &'static str,
    json: &'static str,
    /// Whether the example preset enables an AC sweep.
    ac: bool,
}

/// An action that may need the unsaved-changes prompt first.
#[derive(Clone, Copy)]
enum PendingAction {
    New,
    Open,
    LoadExample(&'static Example),
    Quit,
}

#[derive(Clone, Copy)]
enum DirtyChoice {
    Save,
    Discard,
    Cancel,
}

const EXAMPLES: &[Example] = &[
    Example {
        name: "Voltage divider",
        json: include_str!("../examples/voltage_divider.json"),
        ac: false,
    },
    Example {
        name: "RC low-pass filter",
        json: include_str!("../examples/rc_lowpass.json"),
        ac: true,
    },
    Example {
        name: "RLC resonator",
        json: include_str!("../examples/rlc_resonator.json"),
        ac: true,
    },
    Example {
        name: "Bridge rectifier",
        json: include_str!("../examples/bridge_rectifier.json"),
        ac: false,
    },
    Example {
        name: "Common-emitter amplifier",
        json: include_str!("../examples/common_emitter.json"),
        ac: true,
    },
    Example {
        name: "MOSFET switch",
        json: include_str!("../examples/mosfet_switch.json"),
        ac: false,
    },
    Example {
        name: "Inverting op-amp amplifier",
        json: include_str!("../examples/inverting_amplifier.json"),
        ac: false,
    },
    Example {
        name: "LM358 amplifier on one supply",
        json: include_str!("../examples/lm358_amplifier.json"),
        ac: false,
    },
    Example {
        name: "TL072 audio preamp",
        json: include_str!("../examples/tl072_preamp.json"),
        ac: true,
    },
    Example {
        name: "TL072 low-pass filter",
        json: include_str!("../examples/tl072_filter.json"),
        ac: true,
    },
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AcView {
    Magnitude,
    Phase,
}

#[derive(Debug, Clone, Copy, Default)]
struct Cursors {
    enabled: bool,
    a: Option<usize>,
    b: Option<usize>,
}

/// One results tab, backed by one ngspice process for one analysis.
struct RunTab {
    kind: AnalysisKind,
    sim: SimHandle,
    results: Option<RawFile>,
    selected: Vec<bool>,
    ac_view: AcView,
    cursors: Cursors,
    /// Project snapshot used to produce this run (for OP overlay freshness).
    project: Project,
    picked_up: bool,
}

pub struct RspiceApp {
    editor: Editor,
    runs: Vec<RunTab>,
    active_run: Option<usize>,
    notes: Vec<String>,
    about_open: bool,
    shortcuts_open: bool,
    settings: Settings,
    settings_open: bool,
    analyses: Analyses,
    /// The project's own device models, next to the bundled ones.
    models: ModelStore,
    models_window: ModelsWindow,
    /// Extra SPICE directives for the deck.
    directives: String,
    simulate_open: bool,
    project_path: Option<PathBuf>,
    baseline: Baseline,
    pending: Option<PendingAction>,
    /// Set once the user confirmed quitting; lets the close through even
    /// when discarding left the project dirty.
    closing: bool,
    show_op: bool,
    /// Latest OP result plus the project snapshot it belongs to.
    op_overlay: Option<(Project, RawFile)>,
}

impl Default for RspiceApp {
    fn default() -> Self {
        Self {
            editor: Editor::default(),
            runs: Vec::new(),
            active_run: None,
            notes: Vec::new(),
            about_open: false,
            shortcuts_open: false,
            settings: Settings::load(),
            settings_open: false,
            analyses: Analyses::default(),
            models: ModelStore::default(),
            models_window: ModelsWindow::default(),
            directives: String::new(),
            simulate_open: false,
            project_path: None,
            baseline: Baseline::new(Project::default()),
            pending: None,
            closing: false,
            show_op: false,
            op_overlay: None,
        }
    }
}

impl RspiceApp {
    fn note(&mut self, text: impl Into<String>) {
        self.notes.push(text.into());
        if self.notes.len() > 200 {
            let excess = self.notes.len() - 200;
            self.notes.drain(..excess);
        }
    }

    /// Switch to another project's models, dropping any unsaved draft.
    fn set_models(&mut self, models: ModelStore) {
        self.models = models;
        self.models_window = ModelsWindow::default();
    }

    fn current_project(&self) -> Project {
        Project {
            schematic: self.editor.schematic.clone(),
            analyses: self.analyses.clone(),
            models: self.models.clone(),
            directives: self.directives.clone(),
        }
    }

    fn is_dirty(&self) -> bool {
        self.baseline.is_dirty(&self.current_project())
    }

    /// Run an action now, or queue it behind the unsaved-changes prompt.
    fn request(&mut self, action: PendingAction, ctx: &egui::Context) {
        if self.is_dirty() {
            self.pending = Some(action);
        } else {
            self.perform(action, ctx);
        }
    }

    fn perform(&mut self, action: PendingAction, ctx: &egui::Context) {
        match action {
            PendingAction::New => self.new_project(),
            PendingAction::Open => self.open_project(),
            PendingAction::LoadExample(example) => self.load_example(example),
            PendingAction::Quit => {
                self.closing = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }

    fn unsaved_changes_dialog(&mut self, ctx: &egui::Context) {
        let Some(action) = self.pending else {
            return;
        };
        let mut choice = None;
        egui::Modal::new(egui::Id::new("unsaved_changes")).show(ctx, |ui| {
            ui.heading("Unsaved changes");
            ui.label(match action {
                PendingAction::Quit => "Quit without saving your changes?",
                _ => "Save your changes before continuing?",
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if ui.button("Save").clicked() {
                    choice = Some(DirtyChoice::Save);
                }
                if ui.button("Discard").clicked() {
                    choice = Some(DirtyChoice::Discard);
                }
                if ui.button("Cancel").clicked() {
                    choice = Some(DirtyChoice::Cancel);
                }
            });
        });
        match choice {
            Some(DirtyChoice::Save) => {
                // A cancelled Save As or a failed write aborts the action.
                if self.save_project(false) {
                    self.perform(action, ctx);
                }
                self.pending = None;
            }
            Some(DirtyChoice::Discard) => {
                self.pending = None;
                self.perform(action, ctx);
            }
            Some(DirtyChoice::Cancel) => self.pending = None,
            None => {}
        }
    }

    /// Collect finished runs' results once per frame.
    fn poll_runs(&mut self) {
        let mut op_overlay = None;
        for tab in &mut self.runs {
            if tab.picked_up {
                continue;
            }
            if let Some(result) = tab.sim.take_result() {
                if let Ok(raw) = result {
                    tab.selected = raw
                        .variables
                        .iter()
                        .map(|v| v.name.starts_with("v("))
                        .collect();
                    if tab.kind == AnalysisKind::Op {
                        op_overlay = Some((tab.project.clone(), raw.clone()));
                    }
                    tab.results = Some(raw);
                }
                tab.picked_up = true;
            }
        }
        if let Some(overlay) = op_overlay {
            self.op_overlay = Some(overlay);
        }
    }

    /// Drop stale OP values and hand the current ones to the editor.
    fn sync_op_annotations(&mut self) {
        let current = self.current_project();
        if self
            .op_overlay
            .as_ref()
            .is_some_and(|(project, _)| project != &current)
        {
            self.op_overlay = None;
        }
        let annotations = if self.show_op {
            self.op_overlay
                .as_ref()
                .map(|(_, raw)| OpAnnotations::from_rawfile(raw))
        } else {
            None
        };
        self.editor.set_op_annotations(annotations);
    }

    /// Start one ngspice process per enabled analysis (in parallel), each
    /// with its own results tab.
    fn start_runs(&mut self, ctx: &egui::Context) {
        if self.runs.iter().any(|tab| tab.sim.is_running()) {
            return;
        }
        let netlist = generate_with(&self.editor.schematic, &self.models, &self.directives);
        if netlist.validation.has_errors() {
            self.note("run blocked: fix the netlist errors listed in the console");
            return;
        }
        if !analysis::validate(&self.editor.schematic, &self.analyses).is_empty() {
            self.note("run blocked: fix the analysis settings (Simulate…)");
            return;
        }
        let kinds = self.analyses.enabled();
        if kinds.is_empty() {
            self.note("run blocked: no analysis enabled (Simulate…)");
            return;
        }

        self.op_overlay = None;
        self.runs.clear();
        self.active_run = Some(initial_tab(&kinds));
        let project = self.current_project();
        for kind in &kinds {
            let deck = netlist.run_deck(&kind.spice_line(&self.analyses));
            let sim = SimHandle::new();
            let wake = ctx.clone();
            sim.start(&deck, &self.settings.ngspice_path, move || {
                wake.request_repaint();
            });
            self.runs.push(RunTab {
                kind: *kind,
                sim,
                results: None,
                selected: Vec::new(),
                ac_view: AcView::Magnitude,
                cursors: Cursors::default(),
                project: project.clone(),
                picked_up: false,
            });
        }
        self.note(format!("started {} analysis run(s)", self.runs.len()));
    }

    /// Load a bundled example and preset sensible analyses for it.
    fn load_example(&mut self, example: &Example) {
        match rspice::project::from_json(example.json) {
            Ok(project) => {
                self.cancel_runs();
                self.editor.replace_schematic(project.schematic);
                self.runs.clear();
                self.active_run = None;
                self.project_path = None;
                self.analyses = project.analyses;
                self.set_models(project.models);
                self.directives = project.directives;
                self.analyses.ac.enabled |= example.ac;
                self.op_overlay = None;
                self.baseline.update(self.current_project());
                self.note(format!("loaded example: {}", example.name));
            }
            Err(e) => self.note(format!("example '{}' failed to load: {e}", example.name)),
        }
    }

    fn cancel_runs(&mut self) {
        for tab in &self.runs {
            tab.sim.cancel();
        }
    }

    fn new_project(&mut self) {
        self.cancel_runs();
        self.editor = Editor::default();
        self.set_models(ModelStore::default());
        self.directives.clear();
        self.project_path = None;
        self.runs.clear();
        self.active_run = None;
        self.op_overlay = None;
        self.baseline.update(self.current_project());
    }

    fn open_project(&mut self) {
        let Some(path) = rfd::FileDialog::new()
            .add_filter("rspice project", &["json"])
            .pick_file()
        else {
            return;
        };
        match rspice::project::load(&path) {
            Ok(project) => {
                self.cancel_runs();
                self.analyses = project.analyses;
                self.set_models(project.models);
                self.directives = project.directives;
                self.editor.replace_schematic(project.schematic);
                self.note(format!("opened {}", path.display()));
                self.project_path = Some(path);
                self.runs.clear();
                self.active_run = None;
                self.op_overlay = None;
                self.baseline.update(self.current_project());
            }
            Err(e) => self.note(format!("open failed: {e}")),
        }
    }

    /// Default file name for an exported netlist.
    fn default_export_name(project_path: Option<&std::path::Path>) -> String {
        project_path
            .and_then(|p| p.file_stem())
            .map(|stem| format!("{}.cir", stem.to_string_lossy()))
            .unwrap_or_else(|| "circuit.cir".to_string())
    }

    /// Write the preview deck (circuit + enabled analyses) to a `.cir` file.
    fn export_netlist(&mut self) {
        let text = generate_with(&self.editor.schematic, &self.models, &self.directives)
            .with_analyses(&self.analyses)
            .text;
        let Some(path) = rfd::FileDialog::new()
            .add_filter("SPICE netlist", &["cir"])
            .set_file_name(Self::default_export_name(self.project_path.as_deref()))
            .save_file()
        else {
            return;
        };
        match std::fs::write(&path, text) {
            Ok(()) => self.note(format!("exported netlist to {}", path.display())),
            Err(e) => self.note(format!("export failed: {e}")),
        }
    }

    /// Save the project; returns `false` when the dialog was cancelled or the
    /// write failed.
    fn save_project(&mut self, save_as: bool) -> bool {
        let path = if save_as || self.project_path.is_none() {
            rfd::FileDialog::new()
                .add_filter("rspice project", &["json"])
                .set_file_name("circuit.json")
                .save_file()
        } else {
            self.project_path.clone()
        };
        let Some(path) = path else { return false };
        let project = self.current_project();
        match rspice::project::save(&path, &project) {
            Ok(()) => {
                self.note(format!("saved {}", path.display()));
                self.project_path = Some(path);
                self.baseline.update(project);
                true
            }
            Err(e) => {
                self.note(format!("save failed: {e}"));
                false
            }
        }
    }

    /// List pre-run validation messages in the console: errors first, then
    /// warnings, each colored by severity.
    fn validation_summary(
        &self,
        ui: &mut egui::Ui,
        validation: &Validation,
        analysis_errors: &[String],
    ) {
        if validation.is_clean() && analysis_errors.is_empty() {
            return;
        }
        for error in validation.errors.iter().chain(analysis_errors) {
            ui.label(egui::RichText::new(format!("error: {error}")).color(ERROR_COLOR));
        }
        for warning in &validation.warnings {
            ui.label(
                egui::RichText::new(format!("warning: {warning}"))
                    .color(ui.visuals().warn_fg_color),
            );
        }
        ui.separator();
    }

    fn simulate_dialog(&mut self, ctx: &egui::Context) {
        let mut open = self.simulate_open;
        let mut run = false;
        let mut errors = analysis::validate(&self.editor.schematic, &self.analyses);
        errors.extend(directives::check(&self.directives));
        egui::Window::new("Simulate")
            .open(&mut open)
            .resizable(false)
            .show(ctx, |ui| {
                let a = &mut self.analyses;
                ui.checkbox(&mut a.op, "Operating point  .op");
                ui.separator();

                ui.checkbox(&mut a.tran.enabled, "Transient  .tran");
                ui.add_enabled_ui(a.tran.enabled, |ui| {
                    param_row(ui, "Step", &mut a.tran.step);
                    param_row(ui, "Stop time", &mut a.tran.stop);
                    ui.checkbox(&mut a.tran.uic, "Use initial conditions (uic)");
                });
                ui.separator();

                ui.checkbox(&mut a.ac.enabled, "AC sweep  .ac");
                ui.add_enabled_ui(a.ac.enabled, |ui| {
                    ui.horizontal(|ui| {
                        ui.label("Sweep");
                        ui.selectable_value(&mut a.ac.sweep, SweepType::Decade, "decade");
                        ui.selectable_value(&mut a.ac.sweep, SweepType::Octave, "octave");
                        ui.selectable_value(&mut a.ac.sweep, SweepType::Linear, "linear");
                    });
                    param_row(ui, "Points / interval", &mut a.ac.points);
                    param_row(ui, "Start (Hz)", &mut a.ac.start);
                    param_row(ui, "Stop (Hz)", &mut a.ac.stop);
                });
                ui.separator();

                ui.checkbox(&mut a.dc.enabled, "DC sweep  .dc");
                ui.add_enabled_ui(a.dc.enabled, |ui| {
                    param_row(ui, "Source", &mut a.dc.source);
                    param_row(ui, "Start", &mut a.dc.start);
                    param_row(ui, "Stop", &mut a.dc.stop);
                    param_row(ui, "Step", &mut a.dc.step);
                });
                ui.separator();

                ui.label("Extra SPICE directives");
                ui.add(
                    egui::TextEdit::multiline(&mut self.directives)
                        .id(multiline::id(multiline::DIRECTIVES))
                        .code_editor()
                        .hint_text(".options reltol=1e-4\n.ic v(out)=0")
                        .desired_rows(3)
                        .desired_width(320.0),
                );

                for error in &errors {
                    ui.label(egui::RichText::new(format!("error: {error}")).color(ERROR_COLOR));
                }
                ui.separator();
                ui.horizontal(|ui| {
                    run = ui.button("Run").clicked();
                    if a.enabled().is_empty() {
                        ui.label("no analysis enabled");
                    }
                });
            });
        if run {
            self.start_runs(ctx);
            open = false;
        }
        self.simulate_open = open;
    }

    fn settings_window(&mut self, ctx: &egui::Context) {
        let mut open = self.settings_open;
        let mut save = false;
        let mut browse = false;
        let mut cancel = false;
        egui::Window::new("Settings")
            .open(&mut open)
            .resizable(false)
            .show(ctx, |ui| {
                ui.label("ngspice executable (name on PATH or absolute path)");
                ui.horizontal(|ui| {
                    ui.text_edit_singleline(&mut self.settings.ngspice_path);
                    browse = ui.button("Browse…").clicked();
                });
                ui.label(
                    egui::RichText::new(format!(
                        "Config file: {}",
                        rspice::project::settings::config_path().display()
                    ))
                    .small()
                    .weak(),
                );
                ui.horizontal(|ui| {
                    save = ui.button("Save").clicked();
                    cancel = ui.button("Cancel").clicked();
                });
            });

        if cancel {
            open = false;
        }
        if browse && let Some(path) = rfd::FileDialog::new().pick_file() {
            self.settings.ngspice_path = path.display().to_string();
        }
        if save {
            match self.settings.save() {
                Ok(()) => {
                    self.note(format!(
                        "settings saved to {}",
                        rspice::project::settings::config_path().display()
                    ));
                    open = false;
                }
                Err(e) => self.note(format!("settings save failed: {e}")),
            }
        }
        self.settings_open = open;
    }
}

impl eframe::App for RspiceApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if ctx.input(|i| i.viewport().close_requested()) && !self.closing && self.is_dirty() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            if self.pending.is_none() {
                self.pending = Some(PendingAction::Quit);
            }
        }
        self.poll_runs();
        self.sync_op_annotations();

        let netlist = generate_with(&self.editor.schematic, &self.models, &self.directives);
        let preview = netlist.clone().with_analyses(&self.analyses);
        let analysis_errors = analysis::validate(&self.editor.schematic, &self.analyses);
        let running = self.runs.iter().any(|tab| tab.sim.is_running());
        let can_run = !running
            && !netlist.validation.has_errors()
            && analysis_errors.is_empty()
            && !self.analyses.enabled().is_empty();

        // --- Menu bar ---
        egui::Panel::top("menu_bar").show(ui, |ui| {
            egui::MenuBar::new().ui(ui, |ui| {
                ui.menu_button("File", |ui| {
                    if ui.button("New").clicked() {
                        self.request(PendingAction::New, &ctx);
                        ui.close();
                    }
                    if ui.button("Open…").clicked() {
                        self.request(PendingAction::Open, &ctx);
                        ui.close();
                    }
                    if ui.button("Save").clicked() {
                        self.save_project(false);
                        ui.close();
                    }
                    if ui.button("Save As…").clicked() {
                        self.save_project(true);
                        ui.close();
                    }
                    if ui.button("Export netlist…").clicked() {
                        self.export_netlist();
                        ui.close();
                    }
                    ui.menu_button("Examples", |ui| {
                        for example in EXAMPLES {
                            if ui.button(example.name).clicked() {
                                self.request(PendingAction::LoadExample(example), &ctx);
                                ui.close();
                            }
                        }
                    });
                    ui.separator();
                    if ui.button("Settings…").clicked() {
                        self.settings_open = true;
                        ui.close();
                    }
                    ui.separator();
                    if ui.button("Quit").clicked() {
                        self.request(PendingAction::Quit, &ctx);
                        ui.close();
                    }
                });
                ui.menu_button("Edit", |ui| {
                    if ui
                        .add_enabled(
                            self.editor.can_undo(),
                            egui::Button::new("Undo").shortcut_text("Ctrl+Z"),
                        )
                        .clicked()
                    {
                        self.editor.undo();
                        ui.close();
                    }
                    if ui
                        .add_enabled(
                            self.editor.can_redo(),
                            egui::Button::new("Redo").shortcut_text("Ctrl+Shift+Z"),
                        )
                        .clicked()
                    {
                        self.editor.redo();
                        ui.close();
                    }
                });
                ui.menu_button("View", |ui| {
                    ui.checkbox(&mut self.show_op, "Show operating point");
                    if ui.button("Models…").clicked() {
                        self.models_window.open(None, &self.models);
                        ui.close();
                    }
                });
                ui.menu_button("Simulate", |ui| {
                    if ui.button("Configure analyses…").clicked() {
                        self.simulate_open = true;
                        ui.close();
                    }
                    if ui.button("Run").clicked() {
                        self.start_runs(&ctx);
                        ui.close();
                    }
                });
                ui.menu_button("Help", |ui| {
                    if ui.button("Keyboard shortcuts").clicked() {
                        self.shortcuts_open = true;
                        ui.close();
                    }
                    if ui.button("About").clicked() {
                        self.about_open = true;
                        ui.close();
                    }
                });
            });
        });

        // --- Console (bottom) ---
        egui::Panel::bottom("console")
            .resizable(true)
            .default_size(160.0)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.heading("Console");
                    ui.separator();
                    if ui.add_enabled(can_run, egui::Button::new("Run")).clicked() {
                        self.start_runs(&ctx);
                    }
                    if ui.button("Simulate…").clicked() {
                        self.simulate_open = true;
                    }
                    if ui
                        .add_enabled(running, egui::Button::new("Cancel"))
                        .clicked()
                    {
                        self.cancel_runs();
                    }
                    ui.separator();
                    ui.label(status_line(&self.runs));
                });
                self.validation_summary(ui, &netlist.validation, &analysis_errors);
                egui::ScrollArea::vertical()
                    .stick_to_bottom(true)
                    .show(ui, |ui| {
                        for note in &self.notes {
                            ui.label(egui::RichText::new(note).monospace().weak());
                        }
                        for tab in &self.runs {
                            ui.label(
                                egui::RichText::new(format!("--- {} ---", tab.kind.title()))
                                    .strong(),
                            );
                            ui.add(
                                egui::Label::new(egui::RichText::new(tab.sim.log()).monospace())
                                    .selectable(true),
                            );
                        }
                    });
            });

        // --- Right panel: results tabs + netlist preview ---
        egui::Panel::right("right_panel")
            .default_size(440.0)
            .show(ui, |ui| {
                ui.heading("Results");
                let mut active = self.active_run;
                ui.horizontal_wrapped(|ui| {
                    for (i, tab) in self.runs.iter().enumerate() {
                        if ui
                            .selectable_label(active == Some(i), tab.kind.title())
                            .clicked()
                        {
                            active = Some(i);
                        }
                    }
                });
                self.active_run = active;
                ui.separator();
                match self.active_run.and_then(|i| self.runs.get_mut(i)) {
                    Some(tab) => run_tab_ui(ui, tab),
                    None => {
                        ui.label("No runs yet — configure analyses and press Run.");
                    }
                }

                ui.separator();
                ui.heading("Netlist preview");
                if netlist.validation.has_errors() {
                    ui.label(
                        egui::RichText::new(format!(
                            "{} error(s) — see console",
                            netlist.validation.errors.len()
                        ))
                        .color(ERROR_COLOR),
                    );
                }
                egui::ScrollArea::vertical()
                    .id_salt("netlist_preview")
                    .show(ui, |ui| {
                        ui.add(
                            egui::Label::new(egui::RichText::new(&preview.text).monospace())
                                .selectable(true),
                        );
                    });
            });

        // --- Central schematic canvas ---
        egui::CentralPanel::default().show(ui, |ui| {
            self.editor.ui(ui, &self.models);
        });
        if let Some(name) = self.editor.take_models_request() {
            self.models_window.open(Some(&name), &self.models);
        }
        self.models_window
            .show(&ctx, &mut self.models, &self.editor.schematic);

        // --- About dialog ---
        if self.about_open {
            egui::Window::new("About rspice")
                .open(&mut self.about_open)
                .show(&ctx, |ui| {
                    ui.label(concat!("rspice v", env!("CARGO_PKG_VERSION")));
                    ui.label("Circuit design and simulation GUI.");
                    ui.label("Simulation backend: ngspice (external process).");
                });
        }

        // --- Keyboard shortcuts window ---
        if self.shortcuts_open {
            egui::Window::new("Keyboard shortcuts")
                .open(&mut self.shortcuts_open)
                .resizable(false)
                .show(&ctx, |ui| {
                    egui::Grid::new("shortcuts").striped(true).show(ui, |ui| {
                        for (key, action) in [
                            ("Esc", "Cancel tool action / clear selection"),
                            ("R", "Rotate placement or selection"),
                            ("F", "Flip placement or selection top to bottom"),
                            ("Del / Backspace", "Delete selected components and wires"),
                            ("W", "Wire tool"),
                            ("V", "Select tool"),
                            ("Ctrl/Cmd+Z", "Undo"),
                            ("Ctrl/Cmd+Shift+Z", "Redo"),
                            ("Double-click", "Edit a component"),
                            ("Middle/right drag", "Pan"),
                            ("Mouse wheel", "Zoom around the cursor"),
                        ] {
                            ui.strong(key);
                            ui.label(action);
                            ui.end_row();
                        }
                    });
                });
        }

        // --- Settings dialog ---
        if self.settings_open {
            self.settings_window(&ctx);
        }

        // --- Simulate dialog ---
        if self.simulate_open {
            self.simulate_dialog(&ctx);
        }

        // --- Unsaved-changes prompt (topmost) ---
        self.unsaved_changes_dialog(&ctx);
    }
}

fn status_line(runs: &[RunTab]) -> String {
    if runs.is_empty() {
        return "idle".to_string();
    }
    runs.iter()
        .map(|tab| format!("{}: {}", tab.kind.title(), status_label(tab.sim.status())))
        .collect::<Vec<_>>()
        .join(" · ")
}

fn status_label(status: SimStatus) -> &'static str {
    match status {
        SimStatus::Idle => "idle",
        SimStatus::Running => "running…",
        SimStatus::Done => "done",
        SimStatus::Failed => "failed",
        SimStatus::Cancelled => "cancelled",
    }
}

/// Tab to show when a run starts: the first one with curves, as OP only has
/// a table.
fn initial_tab(kinds: &[AnalysisKind]) -> usize {
    kinds
        .iter()
        .position(|&kind| kind != AnalysisKind::Op)
        .unwrap_or(0)
}

fn run_tab_ui(ui: &mut egui::Ui, tab: &mut RunTab) {
    let Some(raw) = tab.results.as_ref() else {
        let message = match tab.sim.status() {
            SimStatus::Running => "running…",
            SimStatus::Failed => "failed — see the console log",
            SimStatus::Cancelled => "cancelled",
            SimStatus::Done => "done, but no data was produced",
            SimStatus::Idle => "idle",
        };
        ui.label(message);
        return;
    };

    if tab.kind == AnalysisKind::Op {
        op_table(ui, raw);
        return;
    }

    ui.horizontal(|ui| {
        if tab.kind == AnalysisKind::Ac {
            ui.selectable_value(&mut tab.ac_view, AcView::Magnitude, "Magnitude");
            ui.selectable_value(&mut tab.ac_view, AcView::Phase, "Phase (°)");
            ui.separator();
        }
        if ui.checkbox(&mut tab.cursors.enabled, "Cursors").changed() && tab.cursors.enabled {
            tab.cursors.a.get_or_insert(0);
            tab.cursors
                .b
                .get_or_insert(raw.num_points().saturating_sub(1));
        }
    });
    plot_results(
        ui,
        raw,
        &mut tab.selected,
        tab.kind,
        tab.ac_view,
        &mut tab.cursors,
    );
}

fn series_for(raw: &RawFile, name: &str, kind: AnalysisKind, ac_view: AcView) -> Option<Vec<f64>> {
    match (kind, ac_view) {
        (AnalysisKind::Ac, AcView::Magnitude) => raw.magnitude_series(name),
        (AnalysisKind::Ac, AcView::Phase) => raw.phase_series(name),
        _ => raw.real_series(name),
    }
}

/// X value as plotted: AC uses log10(frequency); other analyses use the raw
/// sweep value.
fn plot_x(kind: AnalysisKind, x: f64) -> Option<f64> {
    if kind == AnalysisKind::Ac {
        (x > 0.0).then(|| x.log10())
    } else {
        Some(x)
    }
}

fn nearest_sample(xs: &[f64], target: f64) -> Option<usize> {
    xs.iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| {
            (*a - target)
                .abs()
                .partial_cmp(&(*b - target).abs())
                .unwrap_or(std::cmp::Ordering::Equal)
        })
        .map(|(i, _)| i)
}

fn cursor_delta(a: Option<f64>, b: Option<f64>) -> Option<f64> {
    Some(b? - a?)
}

fn plot_results(
    ui: &mut egui::Ui,
    raw: &RawFile,
    selected: &mut [bool],
    kind: AnalysisKind,
    ac_view: AcView,
    cursors: &mut Cursors,
) {
    let names: Vec<String> = raw.variables.iter().map(|v| v.name.clone()).collect();
    ui.horizontal_wrapped(|ui| {
        for (i, name) in names.iter().enumerate().skip(1) {
            if let Some(selected) = selected.get_mut(i) {
                ui.checkbox(selected, name);
            }
        }
    });

    let x = raw.x_values();
    let log_x = kind == AnalysisKind::Ac;
    let samples: Vec<(usize, f64)> = x
        .iter()
        .enumerate()
        .filter_map(|(i, &value)| plot_x(kind, value).map(|px| (i, px)))
        .collect();

    let mut plot = egui_plot::Plot::new(("waveforms", kind.title()))
        .height(280.0)
        .allow_drag(!cursors.enabled)
        .legend(egui_plot::Legend::default());
    if log_x {
        plot = plot
            .x_grid_spacer(|input| format::decade_grid(input.bounds))
            .custom_x_axes(vec![
                egui_plot::AxisHints::new_x()
                    .label("Frequency (Hz)")
                    // The unit is in the axis label, so decades fit closer
                    // together than the default spacing allows.
                    .label_spacing(28.0..=40.0)
                    .formatter(|mark, _| format::si(10f64.powf(mark.value))),
            ]);
    }
    let response = plot.show(ui, |plot_ui| {
        for (i, name) in names.iter().enumerate().skip(1) {
            if !selected.get(i).copied().unwrap_or(false) {
                continue;
            }
            let Some(ys) = series_for(raw, name, kind, ac_view) else {
                continue;
            };
            let points: Vec<[f64; 2]> = x
                .iter()
                .copied()
                .zip(ys)
                .filter_map(|(x, y)| plot_x(kind, x).map(|px| [px, y]))
                .collect();
            plot_ui.line(egui_plot::Line::new(name.clone(), points));
        }
        if cursors.enabled {
            for (label, index, color) in [
                ("cursor A", cursors.a, egui::Color32::from_rgb(240, 190, 80)),
                ("cursor B", cursors.b, egui::Color32::from_rgb(90, 180, 240)),
            ] {
                if let Some(index) = index
                    && let Some(px) = x.get(index).copied().and_then(|v| plot_x(kind, v))
                {
                    plot_ui.vline(egui_plot::VLine::new(label, px).color(color).width(1.0));
                }
            }
        }
    });

    if cursors.enabled
        && (response.response.clicked() || response.response.dragged())
        && let Some(pointer) = response.response.interact_pointer_pos()
    {
        let target = response.transform.value_from_position(pointer).x;
        let plotted: Vec<f64> = samples.iter().map(|(_, px)| *px).collect();
        if let Some(position) = nearest_sample(&plotted, target) {
            let sample = samples[position].0;
            match (cursors.a, cursors.b) {
                (None, _) => cursors.a = Some(sample),
                (_, None) => cursors.b = Some(sample),
                (Some(a), Some(b)) => {
                    let distance = |index: usize| {
                        x.get(index)
                            .and_then(|&value| plot_x(kind, value))
                            .map_or(f64::INFINITY, |px| (px - target).abs())
                    };
                    if distance(a) <= distance(b) {
                        cursors.a = Some(sample);
                    } else {
                        cursors.b = Some(sample);
                    }
                }
            }
        }
    }

    if cursors.enabled {
        cursor_readout(ui, raw, selected, kind, ac_view, cursors);
    }
}

fn cursor_readout(
    ui: &mut egui::Ui,
    raw: &RawFile,
    selected: &[bool],
    kind: AnalysisKind,
    ac_view: AcView,
    cursors: &Cursors,
) {
    let x = raw.x_values();
    let a_x = cursors.a.and_then(|index| x.get(index).copied());
    let b_x = cursors.b.and_then(|index| x.get(index).copied());
    let fmt_abs_x = |value: Option<f64>| match value {
        Some(value) if kind == AnalysisKind::Ac => format::freq(value.log10()),
        Some(value) => format::si(value),
        None => "—".to_string(),
    };
    let fmt_delta_x = |value: Option<f64>| match value {
        Some(value) if kind == AnalysisKind::Ac => format!("{}Hz", format::si(value)),
        Some(value) => format::si(value),
        None => "—".to_string(),
    };

    egui::Grid::new("cursor_readout")
        .striped(true)
        .show(ui, |ui| {
            ui.strong("Signal");
            ui.strong("A");
            ui.strong("B");
            ui.strong("Δ (B−A)");
            ui.end_row();

            ui.label("x");
            ui.label(fmt_abs_x(a_x));
            ui.label(fmt_abs_x(b_x));
            ui.label(fmt_delta_x(cursor_delta(a_x, b_x)));
            ui.end_row();

            for (i, name) in raw.variables.iter().enumerate().skip(1) {
                if !selected.get(i).copied().unwrap_or(false) {
                    continue;
                }
                let series = series_for(raw, &name.name, kind, ac_view);
                let value = |index: Option<usize>| {
                    index.and_then(|index| series.as_ref()?.get(index).copied())
                };
                let a_value = value(cursors.a);
                let b_value = value(cursors.b);

                ui.label(&name.name);
                ui.label(a_value.map(format::si).unwrap_or_else(|| "—".to_string()));
                ui.label(b_value.map(format::si).unwrap_or_else(|| "—".to_string()));
                ui.label(
                    cursor_delta(a_value, b_value)
                        .map(format::si)
                        .unwrap_or_else(|| "—".to_string()),
                );
                ui.end_row();
            }
        });
}

fn op_table(ui: &mut egui::Ui, raw: &RawFile) {
    egui::ScrollArea::vertical()
        .id_salt("op_table")
        .show(ui, |ui| {
            egui::Grid::new("op_results").striped(true).show(ui, |ui| {
                ui.strong("Variable");
                ui.strong("Kind");
                ui.strong("Value");
                ui.end_row();
                for (i, var) in raw.variables.iter().enumerate() {
                    let Some(value) = raw.data.get(i).and_then(|column| column.first()) else {
                        continue;
                    };
                    ui.label(&var.name);
                    ui.label(&var.kind);
                    ui.label(format!("{:.6e}", value.real()));
                    ui.end_row();
                }
            });
        });
}

fn param_row(ui: &mut egui::Ui, label: &str, value: &mut String) {
    ui.horizontal(|ui| {
        ui.label(label);
        ui.add(egui::TextEdit::singleline(value).desired_width(90.0));
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use rspice::schematic::ComponentKind;

    #[test]
    fn request_prompts_only_for_dirty_projects() {
        let ctx = egui::Context::default();
        let mut app = RspiceApp::default();
        assert!(!app.is_dirty());

        app.request(PendingAction::New, &ctx);
        assert!(app.pending.is_none(), "clean projects act immediately");

        app.editor
            .schematic
            .add_component(ComponentKind::Resistor, (0, 0));
        assert!(app.is_dirty());
        app.request(PendingAction::New, &ctx);
        assert!(matches!(app.pending, Some(PendingAction::New)));
    }

    #[test]
    fn analyses_changes_make_the_project_dirty() {
        let mut app = RspiceApp::default();
        assert!(!app.is_dirty());
        app.analyses.ac.enabled = true;
        assert!(app.is_dirty());
    }

    #[test]
    fn saving_updates_the_baseline() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = RspiceApp {
            project_path: Some(dir.path().join("project.json")),
            ..Default::default()
        };
        app.editor
            .schematic
            .add_component(ComponentKind::Resistor, (0, 0));
        assert!(app.is_dirty());

        assert!(app.save_project(false));
        assert!(!app.is_dirty());

        let loaded = rspice::project::load(app.project_path.as_ref().unwrap()).expect("load");
        assert_eq!(loaded.schematic, app.editor.schematic);
        assert_eq!(loaded.analyses, app.analyses);
    }

    #[test]
    fn new_project_resets_the_baseline() {
        let mut app = RspiceApp::default();
        app.editor
            .schematic
            .add_component(ComponentKind::Resistor, (0, 0));
        app.analyses.ac.enabled = true;
        app.models.save(None, ".model Mine D(IS=1n)").unwrap();
        app.directives = ".temp 50".to_string();
        assert!(app.is_dirty());

        app.new_project();
        assert!(!app.is_dirty());
        assert!(app.models.is_empty() && app.directives.is_empty());
        assert!(app.pending.is_none());
    }

    #[test]
    fn op_overlay_is_cleared_when_the_project_changes() {
        use rspice::sim::RawFile;

        let mut app = RspiceApp {
            show_op: true,
            ..Default::default()
        };
        let raw = RawFile::parse(
            "Title: op\nPlotname: Operating Point\nNo. Variables: 1\nNo. Points: 1\n\
             Variables:\n\t0\tv(out)\tvoltage\nValues:\n 0\t1.0\n",
        )
        .expect("op rawfile");
        app.op_overlay = Some((app.current_project(), raw));
        app.sync_op_annotations();
        assert!(app.op_overlay.is_some());

        app.editor
            .schematic
            .add_component(ComponentKind::Resistor, (0, 0));
        app.sync_op_annotations();
        assert!(app.op_overlay.is_none());
    }

    #[test]
    fn quit_sets_the_closing_flag() {
        let ctx = egui::Context::default();
        let mut app = RspiceApp::default();
        app.perform(PendingAction::Quit, &ctx);
        assert!(app.closing);
    }
}

#[cfg(test)]
mod export_tests {
    use super::*;

    #[test]
    fn default_export_name_uses_the_project_stem() {
        assert_eq!(
            RspiceApp::default_export_name(Some(std::path::Path::new("/tmp/rc filter.json"))),
            "rc filter.cir"
        );
        assert_eq!(RspiceApp::default_export_name(None), "circuit.cir");
    }

    #[test]
    fn export_text_matches_the_preview_deck() {
        let app = RspiceApp::default();
        let preview = generate_with(&app.editor.schematic, &app.models, &app.directives)
            .with_analyses(&app.analyses)
            .text;
        // The export path writes exactly this text.
        assert!(preview.ends_with(".end\n"));
        assert!(preview.contains(".tran"));
    }
}

#[cfg(test)]
mod cursor_tests {
    use super::*;
    use rspice::schematic::ComponentKind;

    #[test]
    fn examples_load_clean_with_their_own_analyses() {
        for example in EXAMPLES {
            let mut app = RspiceApp::default();
            app.load_example(example);
            assert!(!app.is_dirty(), "{}", example.name);
            assert!(
                !app.editor.schematic.components().is_empty(),
                "{}",
                example.name
            );
            assert_eq!(app.analyses.ac.enabled, example.ac, "{}", example.name);
            let stop = match example.name {
                "Bridge rectifier" => "60m",
                "Common-emitter amplifier"
                | "Inverting op-amp amplifier"
                | "LM358 amplifier on one supply"
                | "TL072 audio preamp"
                | "TL072 low-pass filter" => "5m",
                "MOSFET switch" => "3m",
                _ => "10m",
            };
            assert_eq!(app.analyses.tran.stop, stop, "{}", example.name);
        }
    }

    #[test]
    fn runs_open_on_the_first_tab_with_curves() {
        use AnalysisKind::*;
        assert_eq!(initial_tab(&[Op, Ac, Tran]), 1);
        assert_eq!(initial_tab(&[Tran]), 0);
        assert_eq!(initial_tab(&[Op]), 0);
    }

    /// egui paints a "First use of … ID" warning over widgets whose ids clash.
    #[test]
    fn result_tabs_have_no_id_clashes() {
        let raw = RawFile::parse(
            "Title: t\nPlotname: p\nNo. Variables: 2\nNo. Points: 2\nVariables:\n\
             \t0\ttime\ttime\n\t1\tv(out)\tvoltage\nValues:\n\
             0\t1\n\t2\n1\t2\n\t3\n",
        )
        .unwrap();
        for kind in AnalysisKind::ALL {
            let mut app = RspiceApp::default();
            app.load_example(&EXAMPLES[0]);
            app.runs.push(RunTab {
                kind,
                sim: SimHandle::new(),
                results: Some(raw.clone()),
                selected: vec![false, true],
                ac_view: AcView::Magnitude,
                cursors: Cursors {
                    enabled: true,
                    a: Some(0),
                    b: Some(1),
                },
                project: app.current_project(),
                picked_up: true,
            });
            app.active_run = Some(0);
            app.models.save(None, ".model Mine D(IS=1n)").unwrap();
            app.models_window.open(Some("Mine"), &app.models);

            let ctx = egui::Context::default();
            ctx.options_mut(|o| o.warn_on_id_clash = true);
            let mut frame = eframe::Frame::_new_kittest();
            for _ in 0..3 {
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1280.0, 800.0),
                    )),
                    ..Default::default()
                };
                let mut output = ctx.run_ui(input, |ui| eframe::App::ui(&mut app, ui, &mut frame));
                output.textures_delta.clear(); // nothing uploads them here
                let painted = format!("{:?}", output.shapes);
                assert!(painted.contains("Netlist preview"));
                assert!(painted.contains("This project"));
                assert!(!painted.contains("First use of"), "{}", kind.title());
            }
        }
    }

    /// Enter in the model card adds a line; it must not confirm the part
    /// dialog that may be open next to it.
    #[test]
    fn enter_in_the_card_editor_keeps_the_part_dialog_open() {
        let run = |focus_card: bool| {
            let mut app = RspiceApp::default();
            let id = app
                .editor
                .schematic
                .add_component(ComponentKind::Diode, (0, 0));
            app.models.save(None, ".model Mine D(IS=1n)").unwrap();
            app.models_window.open(Some("Mine"), &app.models);
            app.editor.open_dialog_for_test(id);

            let ctx = egui::Context::default();
            let mut frame = eframe::Frame::_new_kittest();
            for step in 0..4 {
                let mut input = egui::RawInput::default();
                if step == 3 {
                    input.events.push(egui::Event::Key {
                        key: egui::Key::Enter,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: egui::Modifiers::NONE,
                    });
                }
                let mut output = ctx.run_ui(input, |ui| eframe::App::ui(&mut app, ui, &mut frame));
                output.textures_delta.clear();
                if focus_card {
                    let card = multiline::id(multiline::MODEL_CARD);
                    ctx.memory_mut(|m| m.request_focus(card));
                }
            }
            app.editor.dialog_is_open()
        };
        assert!(run(true));
        assert!(!run(false), "Enter still confirms the dialog otherwise");
    }

    #[test]
    fn nearest_sample_finds_the_closest_index() {
        let xs = [0.0, 1.0, 2.0, 3.0];
        assert_eq!(nearest_sample(&xs, 1.4), Some(1));
        assert_eq!(nearest_sample(&xs, 1.6), Some(2));
        assert_eq!(nearest_sample(&xs, -5.0), Some(0));
        assert_eq!(nearest_sample(&[], 0.0), None);
    }

    #[test]
    fn ac_axis_uses_log_frequency() {
        assert_eq!(plot_x(AnalysisKind::Ac, 100.0), Some(2.0));
        assert_eq!(plot_x(AnalysisKind::Ac, 0.0), None);
        assert_eq!(plot_x(AnalysisKind::Tran, 0.0), Some(0.0));
    }

    #[test]
    fn delta_is_b_minus_a_and_needs_both_cursors() {
        assert_eq!(cursor_delta(Some(1.0), Some(4.0)), Some(3.0));
        assert_eq!(cursor_delta(None, Some(4.0)), None);
        assert_eq!(cursor_delta(Some(1.0), None), None);
    }
}
