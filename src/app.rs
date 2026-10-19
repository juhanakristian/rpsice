use std::path::PathBuf;

use rspice::analysis::{self, Analyses, AnalysisKind, SweepType};
use rspice::netlist::{Validation, generate};
use rspice::project::Settings;
use rspice::sim::{RawFile, SimHandle, SimStatus};

use crate::editor::Editor;

const ERROR_COLOR: egui::Color32 = egui::Color32::from_rgb(235, 90, 90);

/// Bundled example projects, embedded so they work from any install.
struct Example {
    name: &'static str,
    json: &'static str,
    /// Whether the example preset enables an AC sweep.
    ac: bool,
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
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AcView {
    Magnitude,
    Phase,
}

/// One results tab, backed by one ngspice process for one analysis.
struct RunTab {
    kind: AnalysisKind,
    sim: SimHandle,
    results: Option<RawFile>,
    selected: Vec<bool>,
    ac_view: AcView,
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
    simulate_open: bool,
    project_path: Option<PathBuf>,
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
            simulate_open: false,
            project_path: None,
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

    /// Collect finished runs' results once per frame.
    fn poll_runs(&mut self) {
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
                    tab.results = Some(raw);
                }
                tab.picked_up = true;
            }
        }
    }

    /// Start one ngspice process per enabled analysis (in parallel), each
    /// with its own results tab.
    fn start_runs(&mut self, ctx: &egui::Context) {
        if self.runs.iter().any(|tab| tab.sim.is_running()) {
            return;
        }
        let netlist = generate(&self.editor.schematic);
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

        self.runs.clear();
        self.active_run = Some(0);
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
                picked_up: false,
            });
        }
        self.note(format!("started {} analysis run(s)", self.runs.len()));
    }

    /// Load a bundled example and preset sensible analyses for it.
    fn load_example(&mut self, example: &Example) {
        match rspice::project::from_json(example.json) {
            Ok(schematic) => {
                self.cancel_runs();
                self.editor.replace_schematic(schematic);
                self.runs.clear();
                self.active_run = None;
                self.project_path = None;
                self.analyses = Analyses::default();
                self.analyses.ac.enabled = example.ac;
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
        self.project_path = None;
        self.runs.clear();
        self.active_run = None;
    }

    fn open_project(&mut self) {
        let Some(path) = rfd::FileDialog::new()
            .add_filter("rspice project", &["json"])
            .pick_file()
        else {
            return;
        };
        match rspice::project::load(&path) {
            Ok(schematic) => {
                self.cancel_runs();
                self.editor.replace_schematic(schematic);
                self.note(format!("opened {}", path.display()));
                self.project_path = Some(path);
                self.runs.clear();
                self.active_run = None;
            }
            Err(e) => self.note(format!("open failed: {e}")),
        }
    }

    fn save_project(&mut self, save_as: bool) {
        let path = if save_as || self.project_path.is_none() {
            rfd::FileDialog::new()
                .add_filter("rspice project", &["json"])
                .set_file_name("circuit.json")
                .save_file()
        } else {
            self.project_path.clone()
        };
        let Some(path) = path else { return };
        match rspice::project::save(&path, &self.editor.schematic) {
            Ok(()) => {
                self.note(format!("saved {}", path.display()));
                self.project_path = Some(path);
            }
            Err(e) => self.note(format!("save failed: {e}")),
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
        let errors = analysis::validate(&self.editor.schematic, &self.analyses);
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
        self.poll_runs();

        let netlist = generate(&self.editor.schematic);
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
                        self.new_project();
                        ui.close();
                    }
                    if ui.button("Open…").clicked() {
                        self.open_project();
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
                    ui.menu_button("Examples", |ui| {
                        for example in EXAMPLES {
                            if ui.button(example.name).clicked() {
                                self.load_example(example);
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
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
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
                egui::ScrollArea::vertical().show(ui, |ui| {
                    ui.add(
                        egui::Label::new(egui::RichText::new(&preview.text).monospace())
                            .selectable(true),
                    );
                });
            });

        // --- Central schematic canvas ---
        egui::CentralPanel::default().show(ui, |ui| {
            self.editor.ui(ui);
        });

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

    if tab.kind == AnalysisKind::Ac {
        ui.horizontal(|ui| {
            ui.selectable_value(&mut tab.ac_view, AcView::Magnitude, "Magnitude");
            ui.selectable_value(&mut tab.ac_view, AcView::Phase, "Phase (°)");
        });
    }
    plot_results(ui, raw, &mut tab.selected, tab.kind, tab.ac_view);
}

fn plot_results(
    ui: &mut egui::Ui,
    raw: &RawFile,
    selected: &mut [bool],
    kind: AnalysisKind,
    ac_view: AcView,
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
    let mut plot = egui_plot::Plot::new("waveforms")
        .height(280.0)
        .legend(egui_plot::Legend::default());
    if log_x {
        plot = plot.x_axis_formatter(|mark, _| format_freq(mark.value));
    }
    plot.show(ui, |plot_ui| {
        for (i, name) in names.iter().enumerate().skip(1) {
            if !selected.get(i).copied().unwrap_or(false) {
                continue;
            }
            let ys = match (kind, ac_view) {
                (AnalysisKind::Ac, AcView::Magnitude) => raw.magnitude_series(name),
                (AnalysisKind::Ac, AcView::Phase) => raw.phase_series(name),
                _ => raw.real_series(name),
            };
            let Some(ys) = ys else { continue };
            let points: Vec<[f64; 2]> = x
                .iter()
                .copied()
                .zip(ys)
                .filter_map(|(x, y)| {
                    if log_x {
                        (x > 0.0).then(|| [x.log10(), y])
                    } else {
                        Some([x, y])
                    }
                })
                .collect();
            plot_ui.line(egui_plot::Line::new(name.clone(), points));
        }
    });
}

fn op_table(ui: &mut egui::Ui, raw: &RawFile) {
    egui::ScrollArea::vertical().show(ui, |ui| {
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

/// Axis label for a log10-frequency value.
fn format_freq(exponent: f64) -> String {
    let f = 10f64.powf(exponent);
    let (divisor, suffix) = if f >= 1e9 {
        (1e9, "G")
    } else if f >= 1e6 {
        (1e6, "M")
    } else if f >= 1e3 {
        (1e3, "k")
    } else if f >= 1.0 {
        (1.0, "")
    } else {
        return format!("{f:.3}");
    };
    let scaled = f / divisor;
    if (scaled - scaled.round()).abs() < 1e-6 {
        format!("{}{suffix}", scaled.round())
    } else {
        format!("{scaled:.1}{suffix}")
    }
}

fn param_row(ui: &mut egui::Ui, label: &str, value: &mut String) {
    ui.horizontal(|ui| {
        ui.label(label);
        ui.add(egui::TextEdit::singleline(value).desired_width(90.0));
    });
}
