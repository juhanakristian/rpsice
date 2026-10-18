use rspice::sim::{RawFile, SimHandle, SimStatus, rc_demo_deck};

pub struct RspiceApp {
    sim: SimHandle,
    results: Option<RawFile>,
    selected: Vec<bool>,
    about_open: bool,
}

impl Default for RspiceApp {
    fn default() -> Self {
        Self {
            sim: SimHandle::new(),
            results: None,
            selected: Vec::new(),
            about_open: false,
        }
    }
}

impl eframe::App for RspiceApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();

        // Pick up a finished run's results.
        if let Some(Ok(raw)) = self.sim.take_result() {
            self.selected = raw.variables.iter().map(|v| v.name == "v(out)").collect();
            self.results = Some(raw);
        }

        // --- Menu bar ---
        egui::Panel::top("menu_bar").show(ui, |ui| {
            egui::MenuBar::new().ui(ui, |ui| {
                ui.menu_button("File", |ui| {
                    if ui.button("Quit").clicked() {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                });
                ui.menu_button("Help", |ui| {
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
                    let running = self.sim.is_running();
                    if ui
                        .add_enabled(!running, egui::Button::new("Run RC demo"))
                        .clicked()
                    {
                        let wake_ctx = ctx.clone();
                        self.sim.start(&rc_demo_deck(), "ngspice", move || {
                            wake_ctx.request_repaint();
                        });
                    }
                    if ui
                        .add_enabled(running, egui::Button::new("Cancel"))
                        .clicked()
                    {
                        self.sim.cancel();
                    }
                    let status = match self.sim.status() {
                        SimStatus::Idle => "idle",
                        SimStatus::Running => "running…",
                        SimStatus::Done => "done",
                        SimStatus::Failed => "failed (see log)",
                        SimStatus::Cancelled => "cancelled",
                    };
                    ui.label(format!("status: {status}"));
                });
                let log = self.sim.log();
                egui::ScrollArea::vertical()
                    .stick_to_bottom(true)
                    .show(ui, |ui| {
                        ui.add(
                            egui::Label::new(egui::RichText::new(log).monospace()).selectable(true),
                        );
                    });
            });

        // --- Right panel: waveforms + netlist preview ---
        egui::Panel::right("right_panel")
            .default_size(440.0)
            .show(ui, |ui| {
                ui.heading("Waveforms");
                ui.separator();
                if let Some(raw) = &self.results {
                    let names: Vec<&str> = raw.variables.iter().map(|v| v.name.as_str()).collect();
                    ui.horizontal_wrapped(|ui| {
                        for (i, name) in names.iter().enumerate().skip(1) {
                            ui.checkbox(&mut self.selected[i], *name);
                        }
                    });
                    let x = raw.x_values();
                    egui_plot::Plot::new("waveforms")
                        .height(280.0)
                        .legend(egui_plot::Legend::default())
                        .show(ui, |plot_ui| {
                            for (i, name) in names.iter().enumerate().skip(1) {
                                if self.selected[i]
                                    && let Some(ys) = raw.real_series(name)
                                {
                                    let pts: Vec<[f64; 2]> =
                                        x.iter().copied().zip(ys).map(|(x, y)| [x, y]).collect();
                                    plot_ui.line(egui_plot::Line::new((*name).to_string(), pts));
                                }
                            }
                        });
                } else {
                    ui.label("No results yet — press “Run RC demo”.");
                }

                ui.separator();
                ui.heading("Netlist preview");
                egui::ScrollArea::vertical().show(ui, |ui| {
                    ui.add(
                        egui::Label::new(egui::RichText::new(rc_demo_deck()).monospace())
                            .selectable(true),
                    );
                });
            });

        // --- Central canvas placeholder (ticket 03) ---
        egui::CentralPanel::default().show(ui, |ui| {
            ui.centered_and_justified(|ui| {
                ui.label("Schematic canvas — coming in ticket 03");
            });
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
    }
}
