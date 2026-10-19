//! Schematic editor canvas: grid, pan/zoom, placement, wiring, editing.
//!
//! Tools: `Select` (click / marquee / drag-move / rotate / delete /
//! double-click to edit), `Place(kind)` (ghost follows the snapped cursor,
//! click places, Esc or right-click cancels), and `Wire` (click-to-click
//! Manhattan segments, double-click or Esc ends the chain). Undo/redo
//! arrives in ticket 09.

use std::collections::HashSet;

use egui::{Color32, Key, Painter, PointerButton, Pos2, Rect, Sense, Stroke, Vec2};
use rspice::schematic::nets::compute_nets;
use rspice::schematic::{
    Component, ComponentKind, GridPos, PulseParams, Rotation, Schematic, SinParams, Waveform,
};

/// Screen pixels per grid cell at zoom 1.0.
const GRID_PX: f32 = 10.0;
const MIN_ZOOM: f32 = 0.2;
const MAX_ZOOM: f32 = 12.0;
/// Maximum snapshot depth for undo.
const UNDO_LIMIT: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tool {
    Select,
    Place(ComponentKind),
    Wire,
}

enum Drag {
    /// Moving the selection: original positions + drag start (world) and
    /// the schematic state before the drag (committed as one undo step).
    Move {
        start: (f32, f32),
        originals: Vec<(u64, GridPos)>,
        before: Schematic,
    },
    /// Rubber-band selection from `start` (world).
    Marquee { start: (f32, f32) },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SourceKind {
    Dc,
    Sin,
    Pulse,
}

/// Waveform editor state; keeps all three parameter sets so switching the
/// radio button does not discard what was typed.
struct SourceEdit {
    kind: SourceKind,
    ac: String,
    sin: SinParams,
    pulse: PulseParams,
}

impl SourceEdit {
    fn from_component(c: &Component) -> Self {
        let mut edit = Self::from_waveform(c.waveform.as_ref());
        edit.ac = c.ac_amplitude.clone();
        edit
    }

    fn from_waveform(waveform: Option<&Waveform>) -> Self {
        let mut edit = Self {
            kind: SourceKind::Dc,
            ac: "1".to_string(),
            sin: SinParams::default(),
            pulse: PulseParams::default(),
        };
        match waveform {
            Some(Waveform::Sin(p)) => {
                edit.kind = SourceKind::Sin;
                edit.sin = p.clone();
            }
            Some(Waveform::Pulse(p)) => {
                edit.kind = SourceKind::Pulse;
                edit.pulse = p.clone();
            }
            None => {}
        }
        edit
    }
}

struct EditDialog {
    id: u64,
    designator: String,
    value: String,
    show_value: bool,
    source: Option<SourceEdit>,
    first_frame: bool,
}

pub struct Editor {
    pub schematic: Schematic,
    tool: Tool,
    selection: HashSet<u64>,
    /// Pan offset in screen pixels.
    pan: Vec2,
    zoom: f32,
    place_rotation: Rotation,
    drag: Option<Drag>,
    dialog: Option<EditDialog>,
    /// Grid coordinates under the cursor, for the status hint.
    hover: Option<GridPos>,
    /// In-progress wire chain anchor (Wire tool).
    wire_anchor: Option<GridPos>,
    wire_selection: HashSet<u64>,
    undo: Vec<Schematic>,
    redo: Vec<Schematic>,
}

impl Default for Editor {
    fn default() -> Self {
        Self {
            schematic: Schematic::new(),
            tool: Tool::Select,
            selection: HashSet::new(),
            pan: Vec2::ZERO,
            zoom: 1.0,
            place_rotation: Rotation::R0,
            drag: None,
            dialog: None,
            hover: None,
            wire_anchor: None,
            wire_selection: HashSet::new(),
            undo: Vec::new(),
            redo: Vec::new(),
        }
    }
}

impl Editor {
    /// Render toolbar + canvas; called inside the central panel.
    pub fn ui(&mut self, ui: &mut egui::Ui) {
        self.toolbar(ui);
        ui.separator();
        egui::Panel::bottom("editor_status_bar").show(ui, |ui| self.status_bar(ui));
        self.canvas(ui);
        self.edit_dialog(ui.ctx());
    }

    fn status_bar(&self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let tool = match self.tool {
                Tool::Select => "Select".to_string(),
                Tool::Place(kind) => format!("Place {}", kind.prefix()),
                Tool::Wire => "Wire".to_string(),
            };
            ui.label(format!("Tool: {tool}"));
            ui.separator();
            match self.hover {
                Some((x, y)) => ui.label(format!("grid ({x}, {y})")),
                None => ui.label("grid (—, —)"),
            };
            if self.wire_anchor.is_some() {
                ui.separator();
                ui.label("wire in progress — Esc to end");
            }
        });
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Restore the previous snapshot.
    pub fn undo(&mut self) {
        let Some(previous) = self.undo.pop() else {
            return;
        };
        let current = std::mem::replace(&mut self.schematic, previous);
        self.redo.push(current);
        self.clear_transient_state();
    }

    /// Re-apply the most recently undone snapshot.
    pub fn redo(&mut self) {
        let Some(next) = self.redo.pop() else {
            return;
        };
        let current = std::mem::replace(&mut self.schematic, next);
        self.undo.push(current);
        self.clear_transient_state();
    }

    /// Snapshot the schematic before a mutation.
    fn push_undo(&mut self) {
        self.record_undo(self.schematic.clone());
    }

    /// Push an already-captured pre-mutation snapshot.
    fn record_undo(&mut self, before: Schematic) {
        if self.undo.len() >= UNDO_LIMIT {
            self.undo.remove(0);
        }
        self.undo.push(before);
        self.redo.clear();
    }

    fn clear_transient_state(&mut self) {
        self.selection.clear();
        self.wire_selection.clear();
        self.drag = None;
        self.dialog = None;
        self.wire_anchor = None;
    }

    /// Replace the whole schematic (New/Open) and drop UI state that refers
    /// to the old item ids.
    pub fn replace_schematic(&mut self, schematic: Schematic) {
        self.schematic = schematic;
        self.undo.clear();
        self.redo.clear();
        self.clear_transient_state();
        self.tool = Tool::Select;
    }

    fn toolbar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.selectable_label(self.tool == Tool::Select, "Select")
                .clicked()
                .then(|| self.tool = Tool::Select);
            ui.separator();
            for kind in ComponentKind::ALL {
                if ui
                    .selectable_label(self.tool == Tool::Place(kind), kind.prefix())
                    .clicked()
                {
                    self.tool = Tool::Place(kind);
                }
            }
            ui.separator();
            if ui
                .selectable_label(self.tool == Tool::Wire, "Wire")
                .clicked()
            {
                self.tool = Tool::Wire;
            }
            ui.separator();
            let hint = match self.tool {
                Tool::Select => {
                    "drag: move · marquee on empty · R rotate · Del delete · dbl-click edit"
                }
                Tool::Place(_) => "click: place · R rotate · Esc/right-click: cancel",
                Tool::Wire => "click: vertex · double-click: end · Esc: cancel",
            };
            ui.label(hint);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Reset view").clicked() {
                    self.pan = Vec2::ZERO;
                    self.zoom = 1.0;
                }
                ui.label(format!("{:.0}%", self.zoom * 100.0));
            });
        });
    }

    fn canvas(&mut self, ui: &mut egui::Ui) {
        let rect = ui.available_rect_before_wrap();
        let response = ui.allocate_rect(rect, Sense::click_and_drag());
        let painter = ui.painter_at(rect);
        let ctx = ui.ctx().clone();

        self.hover = response
            .hover_pos()
            .map(|p| snap(self.screen_to_world(rect, p)));

        // --- Pan & zoom ---
        if response.dragged_by(PointerButton::Middle)
            || response.dragged_by(PointerButton::Secondary)
        {
            self.pan += response.drag_delta();
        }
        if response.contains_pointer() {
            let scroll = ctx.input(|i| i.smooth_scroll_delta.y);
            let pinch = ctx.input(|i| i.zoom_delta());
            let factor = pinch * (scroll * 0.002).exp();
            if (factor - 1.0).abs() > f32::EPSILON
                && let Some(cursor) = response.hover_pos()
            {
                let new_zoom = (self.zoom * factor).clamp(MIN_ZOOM, MAX_ZOOM);
                let real_factor = new_zoom / self.zoom;
                // Keep the world point under the cursor fixed.
                let local = cursor - rect.min - self.pan;
                self.pan -= local * (real_factor - 1.0);
                self.zoom = new_zoom;
            }
        }

        // --- Keyboard ---
        if !ctx.egui_wants_keyboard_input() {
            let (undo, redo) = ctx.input(|i| {
                let command = i.modifiers.command || i.modifiers.ctrl;
                (
                    command && !i.modifiers.shift && i.key_pressed(Key::Z),
                    command
                        && ((i.modifiers.shift && i.key_pressed(Key::Z)) || i.key_pressed(Key::Y)),
                )
            });
            if undo {
                self.undo();
            } else if redo {
                self.redo();
            }
        }
        if response.contains_pointer() && !ctx.egui_wants_keyboard_input() {
            if ctx.input(|i| i.key_pressed(Key::Escape)) {
                match self.tool {
                    Tool::Place(_) => self.tool = Tool::Select,
                    Tool::Wire => {
                        // First Esc ends the in-progress chain, second
                        // leaves the wire tool.
                        if self.wire_anchor.take().is_none() {
                            self.tool = Tool::Select;
                        }
                    }
                    Tool::Select => {
                        self.selection.clear();
                        self.wire_selection.clear();
                    }
                }
            }
            if ctx.input(|i| i.key_pressed(Key::V)) {
                self.tool = Tool::Select;
                self.wire_anchor = None;
            }
            if ctx.input(|i| i.key_pressed(Key::W)) {
                self.tool = Tool::Wire;
            }
            if ctx.input(|i| i.key_pressed(Key::R)) {
                match self.tool {
                    Tool::Place(_) => self.place_rotation = self.place_rotation.cw(),
                    Tool::Select => {
                        if !self.selection.is_empty() {
                            self.push_undo();
                            for &id in &self.selection {
                                if let Some(c) = self.schematic.component_mut(id) {
                                    c.rotation = c.rotation.cw();
                                }
                            }
                        }
                    }
                    Tool::Wire => {}
                }
            }
            if ctx.input(|i| i.key_pressed(Key::Delete) || i.key_pressed(Key::Backspace))
                && (!self.selection.is_empty() || !self.wire_selection.is_empty())
            {
                self.push_undo();
                self.schematic.remove_components(&self.selection);
                self.schematic.remove_wires(&self.wire_selection);
                self.selection.clear();
                self.wire_selection.clear();
            }
        }

        // --- Primary-button drags (Select tool) ---
        if self.tool == Tool::Select {
            if response.drag_started_by(PointerButton::Primary)
                && let Some(start_screen) = response.interact_pointer_pos()
            {
                let start = self.screen_to_world(rect, start_screen);
                self.drag = match self.schematic.component_at(start) {
                    Some(hit) => {
                        if !self.selection.contains(&hit) {
                            self.selection = HashSet::from([hit]);
                        }
                        let originals = self
                            .selection
                            .iter()
                            .filter_map(|&id| self.schematic.component(id).map(|c| (id, c.pos)))
                            .collect();
                        Some(Drag::Move {
                            start,
                            originals,
                            before: self.schematic.clone(),
                        })
                    }
                    None => Some(Drag::Marquee { start }),
                };
            }
            if response.dragged_by(PointerButton::Primary)
                && let Some(cur_screen) = response.interact_pointer_pos()
                && let Some(Drag::Move {
                    start, originals, ..
                }) = &self.drag
            {
                let cur = self.screen_to_world(rect, cur_screen);
                let delta = (
                    (cur.0 - start.0).round() as i32,
                    (cur.1 - start.1).round() as i32,
                );
                for (id, orig) in originals {
                    if let Some(c) = self.schematic.component_mut(*id) {
                        c.pos = (orig.0 + delta.0, orig.1 + delta.1);
                    }
                }
            }
            if response.drag_stopped_by(PointerButton::Primary) {
                let cur = response
                    .interact_pointer_pos()
                    .map(|pos| self.screen_to_world(rect, pos));
                match self.drag.take() {
                    Some(Drag::Marquee { start }) => {
                        if let Some(cur) = cur {
                            let lo = (start.0.min(cur.0), start.1.min(cur.1));
                            let hi = (start.0.max(cur.0), start.1.max(cur.1));
                            let found = self.schematic.components_in_rect(lo, hi);
                            let found_wires = self.schematic.wires_in_rect(lo, hi);
                            let shift = ctx.input(|i| i.modifiers.shift);
                            if shift {
                                self.selection.extend(found);
                                self.wire_selection.extend(found_wires);
                            } else {
                                self.selection = found.into_iter().collect();
                                self.wire_selection = found_wires.into_iter().collect();
                            }
                        }
                    }
                    Some(Drag::Move {
                        originals, before, ..
                    }) => {
                        let moved = originals.iter().any(|(id, original)| {
                            self.schematic
                                .component(*id)
                                .is_some_and(|c| c.pos != *original)
                        });
                        if moved {
                            self.record_undo(before);
                        }
                    }
                    None => {}
                }
            }
        }

        // --- Clicks ---
        if response.clicked()
            && let Some(pos) = response.interact_pointer_pos()
        {
            let world = self.screen_to_world(rect, pos);
            match self.tool {
                Tool::Place(kind) => {
                    self.push_undo();
                    let id = self.schematic.add_component(kind, snap(world));
                    self.schematic.component_mut(id).unwrap().rotation = self.place_rotation;
                }
                Tool::Wire => {
                    let p = snap(world);
                    match self.wire_anchor {
                        None => self.wire_anchor = Some(p),
                        Some(anchor) => {
                            self.commit_route(anchor, p);
                            self.wire_anchor = Some(p);
                        }
                    }
                }
                Tool::Select => {
                    let shift = ctx.input(|i| i.modifiers.shift);
                    match self.schematic.component_at(world) {
                        Some(hit) if shift => {
                            if !self.selection.insert(hit) {
                                self.selection.remove(&hit);
                            }
                        }
                        Some(hit) => {
                            self.selection = HashSet::from([hit]);
                            self.wire_selection.clear();
                        }
                        None => match self.schematic.wire_at(world, 0.4) {
                            Some(w) if shift => {
                                if !self.wire_selection.insert(w) {
                                    self.wire_selection.remove(&w);
                                }
                            }
                            Some(w) => {
                                self.wire_selection = HashSet::from([w]);
                                self.selection.clear();
                            }
                            None if !shift => {
                                self.selection.clear();
                                self.wire_selection.clear();
                            }
                            None => {}
                        },
                    }
                }
            }
        }
        if self.tool == Tool::Wire && response.double_clicked() {
            // The click above already committed the segment; end the chain.
            self.wire_anchor = None;
        }
        if self.tool == Tool::Select
            && response.double_clicked()
            && let Some(pos) = response.interact_pointer_pos()
        {
            let world = self.screen_to_world(rect, pos);
            if let Some(id) = self.schematic.component_at(world) {
                let c = self.schematic.component(id).unwrap();
                self.dialog = Some(EditDialog {
                    id,
                    designator: c.designator.clone(),
                    value: c.value.clone(),
                    show_value: c.kind.has_value(),
                    source: c.kind.is_source().then(|| SourceEdit::from_component(c)),
                    first_frame: true,
                });
            }
        }
        if response.clicked_by(PointerButton::Secondary) && matches!(self.tool, Tool::Place(_)) {
            self.tool = Tool::Select;
        }

        // --- Paint ---
        painter.rect_filled(rect, 0, ui.visuals().extreme_bg_color);
        self.draw_grid(&painter, rect);

        let nets = compute_nets(&self.schematic);
        let wire_color = ui.visuals().text_color();
        let selected_color = ui.visuals().selection.stroke.color;
        for w in self.schematic.wires() {
            let a = self.world_to_screen(rect, (w.start.0 as f32, w.start.1 as f32));
            let b = self.world_to_screen(rect, (w.end.0 as f32, w.end.1 as f32));
            let color = if self.wire_selection.contains(&w.id) {
                selected_color
            } else {
                wire_color
            };
            painter.line_segment([a, b], Stroke::new(2.0, color));
        }

        // In-progress wire: preview the Manhattan route to the cursor.
        if let Tool::Wire = self.tool
            && let Some(anchor) = self.wire_anchor
            && let Some(h) = self.hover
        {
            let color = wire_color.gamma_multiply(0.5);
            let stroke = Stroke::new(1.5, color);
            let a = self.world_to_screen(rect, (anchor.0 as f32, anchor.1 as f32));
            let b = self.world_to_screen(rect, (h.0 as f32, h.1 as f32));
            if anchor.0 == h.0 || anchor.1 == h.1 {
                painter.line_segment([a, b], stroke);
            } else {
                let corner = self.world_to_screen(rect, (h.0 as f32, anchor.1 as f32));
                painter.line_segment([a, corner], stroke);
                painter.line_segment([corner, b], stroke);
            }
            painter.circle_filled(a, 3.0, color);
        }

        for c in self.schematic.components() {
            let selected = self.selection.contains(&c.id);
            let color = if selected {
                ui.visuals().selection.stroke.color
            } else {
                ui.visuals().text_color()
            };
            self.draw_component(&painter, rect, c, color, false);
        }
        // Placement ghost.
        if let Tool::Place(kind) = self.tool
            && let Some(g) = self.hover
        {
            let ghost = Component {
                id: u64::MAX,
                kind,
                designator: kind.prefix().to_string(),
                value: kind.default_value().to_string(),
                waveform: None,
                ac_amplitude: "1".to_string(),
                pos: g,
                rotation: self.place_rotation,
            };
            let color = ui.visuals().text_color().gamma_multiply(0.45);
            self.draw_component(&painter, rect, &ghost, color, true);
        }
        // Junction dots on top of the wires they join.
        for p in &nets.junctions {
            painter.circle_filled(
                self.world_to_screen(rect, (p.0 as f32, p.1 as f32)),
                3.0,
                wire_color,
            );
        }
        // Flag pins that connect to nothing.
        let flag = Color32::from_rgb(235, 90, 90);
        for &(_, _, pos) in &nets.unconnected_pins {
            painter.circle_stroke(
                self.world_to_screen(rect, (pos.0 as f32, pos.1 as f32)),
                5.0,
                Stroke::new(1.5, flag),
            );
        }
        // Marquee rectangle.
        if let Some(Drag::Marquee { start }) = self.drag
            && response.dragged_by(PointerButton::Primary)
            && let Some(cur) = response.interact_pointer_pos()
        {
            let a = self.world_to_screen(rect, start);
            let mrect = Rect::from_two_pos(a, cur);
            let sel = &ui.visuals().selection;
            painter.rect_filled(mrect, 0, sel.bg_fill.gamma_multiply(0.15));
            painter.rect_stroke(
                mrect,
                0,
                Stroke::new(1.0, sel.stroke.color),
                egui::StrokeKind::Outside,
            );
        }
    }

    fn edit_dialog(&mut self, ctx: &egui::Context) {
        let Some(dlg) = &mut self.dialog else { return };
        let EditDialog {
            designator,
            value,
            show_value,
            source,
            first_frame,
            ..
        } = dlg;

        let mut open = true;
        let mut apply = false;
        let mut cancel = false;
        egui::Window::new("Edit component")
            .collapsible(false)
            .resizable(false)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Designator");
                    ui.text_edit_singleline(designator);
                });
                match source {
                    None => {
                        if *show_value {
                            ui.horizontal(|ui| {
                                ui.label("Value");
                                let edit = ui.text_edit_singleline(value);
                                if *first_frame {
                                    edit.request_focus();
                                }
                            });
                        }
                    }
                    Some(src) => {
                        ui.horizontal(|ui| {
                            ui.label("Waveform");
                            ui.selectable_value(&mut src.kind, SourceKind::Dc, "DC");
                            ui.selectable_value(&mut src.kind, SourceKind::Sin, "SIN");
                            ui.selectable_value(&mut src.kind, SourceKind::Pulse, "PULSE");
                        });
                        param_row(ui, "AC amplitude", &mut src.ac);
                        match src.kind {
                            SourceKind::Dc => {
                                ui.horizontal(|ui| {
                                    ui.label("DC value");
                                    let edit = ui.text_edit_singleline(value);
                                    if *first_frame {
                                        edit.request_focus();
                                    }
                                });
                            }
                            SourceKind::Sin => {
                                param_row(ui, "Offset", &mut src.sin.offset);
                                param_row(ui, "Amplitude", &mut src.sin.amplitude);
                                param_row(ui, "Frequency", &mut src.sin.freq);
                                param_row(ui, "Delay", &mut src.sin.delay);
                                param_row(ui, "Damping (theta)", &mut src.sin.theta);
                            }
                            SourceKind::Pulse => {
                                param_row(ui, "Initial", &mut src.pulse.initial);
                                param_row(ui, "Pulsed", &mut src.pulse.pulsed);
                                param_row(ui, "Delay", &mut src.pulse.delay);
                                param_row(ui, "Rise", &mut src.pulse.rise);
                                param_row(ui, "Fall", &mut src.pulse.fall);
                                param_row(ui, "Width", &mut src.pulse.width);
                                param_row(ui, "Period", &mut src.pulse.period);
                            }
                        }
                    }
                }
                *first_frame = false;
                ui.horizontal(|ui| {
                    if ui.button("OK").clicked() || ui.input(|i| i.key_pressed(Key::Enter)) {
                        apply = true;
                    }
                    if ui.button("Cancel").clicked() {
                        cancel = true;
                    }
                });
            });

        if apply || cancel || !open {
            if apply && let Some(dlg) = self.dialog.take() {
                self.apply_edit_dialog(dlg);
            } else {
                self.dialog = None;
            }
        }
    }

    /// Commit dialog edits as one undoable change (no-op when nothing
    /// changed).
    fn apply_edit_dialog(&mut self, dlg: EditDialog) {
        let Some(current) = self.schematic.component(dlg.id) else {
            return;
        };
        let designator = dlg.designator.trim();
        let designator = if designator.is_empty() {
            current.designator.clone()
        } else {
            designator.to_string()
        };
        let value = dlg.value.trim().to_string();
        let (waveform, ac_amplitude) = match &dlg.source {
            Some(src) => (
                match src.kind {
                    SourceKind::Dc => None,
                    SourceKind::Sin => Some(Waveform::Sin(src.sin.clone())),
                    SourceKind::Pulse => Some(Waveform::Pulse(src.pulse.clone())),
                },
                src.ac.trim().to_string(),
            ),
            None => (current.waveform.clone(), current.ac_amplitude.clone()),
        };
        if current.designator == designator
            && current.value == value
            && current.waveform == waveform
            && current.ac_amplitude == ac_amplitude
        {
            return;
        }
        self.push_undo();
        if let Some(c) = self.schematic.component_mut(dlg.id) {
            c.designator = designator;
            c.value = value;
            c.waveform = waveform;
            c.ac_amplitude = ac_amplitude;
        }
    }

    /// Route one wire step from `a` to `b`: a straight segment when the two
    /// points share a row or column, otherwise an L (horizontal first).
    fn commit_route(&mut self, a: GridPos, b: GridPos) {
        if a == b {
            return;
        }
        let before = self.schematic.clone();
        let added = if a.0 == b.0 || a.1 == b.1 {
            self.schematic.add_wire(a, b).is_some()
        } else {
            let corner = (b.0, a.1);
            let first = self.schematic.add_wire(a, corner).is_some();
            let second = self.schematic.add_wire(corner, b).is_some();
            first || second
        };
        if added {
            self.record_undo(before);
        }
    }

    // --- Coordinates ---

    fn world_to_screen(&self, rect: Rect, w: (f32, f32)) -> Pos2 {
        let grid_px = GRID_PX * self.zoom;
        rect.min + self.pan + Vec2::new(w.0 * grid_px, w.1 * grid_px)
    }

    fn screen_to_world(&self, rect: Rect, s: Pos2) -> (f32, f32) {
        let grid_px = GRID_PX * self.zoom;
        let local = s - rect.min - self.pan;
        (local.x / grid_px, local.y / grid_px)
    }

    fn draw_grid(&self, painter: &Painter, rect: Rect) {
        let grid_px = GRID_PX * self.zoom;
        // Keep at least ~8px between dots: step 1, 2, 4, 8, …
        let mut step = 1i32;
        while grid_px * (step as f32) < 8.0 {
            step *= 2;
        }
        let lo = self.screen_to_world(rect, rect.min);
        let hi = self.screen_to_world(rect, rect.max);
        let color = ui_weak_grid_color(painter);
        let gx0 = (lo.0 / step as f32).floor() as i32 * step;
        let gy0 = (lo.1 / step as f32).floor() as i32 * step;
        let mut gy = gy0;
        while (gy as f32) <= hi.1 {
            let mut gx = gx0;
            while (gx as f32) <= hi.0 {
                painter.circle_filled(
                    self.world_to_screen(rect, (gx as f32, gy as f32)),
                    1.0,
                    color,
                );
                gx += step;
            }
            gy += step;
        }
    }

    fn draw_component(
        &self,
        painter: &Painter,
        rect: Rect,
        c: &Component,
        color: Color32,
        ghost: bool,
    ) {
        let to_screen = |lx: f32, ly: f32| -> Pos2 {
            let (rx, ry) = rot(c.rotation, lx, ly);
            self.world_to_screen(rect, (c.pos.0 as f32 + rx, c.pos.1 as f32 + ry))
        };
        draw_symbol(painter, &to_screen, c.kind, color);

        // Pin terminals.
        for (px, py) in c.pin_positions() {
            painter.circle_filled(
                self.world_to_screen(rect, (px as f32, py as f32)),
                2.5,
                color,
            );
        }

        if !ghost && c.kind.has_value() {
            let (min, max) = c.bounds();
            let font = egui::FontId::proportional(12.0);
            painter.text(
                self.world_to_screen(rect, (min.0 as f32, min.1 as f32 - 0.2)),
                egui::Align2::LEFT_BOTTOM,
                &c.designator,
                font.clone(),
                color,
            );
            painter.text(
                self.world_to_screen(rect, (min.0 as f32, max.1 as f32 + 0.3)),
                egui::Align2::LEFT_TOP,
                &c.value,
                font,
                color.gamma_multiply(0.8),
            );
        }
    }
}

fn param_row(ui: &mut egui::Ui, label: &str, value: &mut String) {
    ui.horizontal(|ui| {
        ui.label(label);
        ui.add(egui::TextEdit::singleline(value).desired_width(90.0));
    });
}

fn snap(w: (f32, f32)) -> GridPos {
    (w.0.round() as i32, w.1.round() as i32)
}

/// Rotate a fractional local offset (mirrors `Rotation::apply` for i32).
fn rot(rotation: Rotation, x: f32, y: f32) -> (f32, f32) {
    match rotation {
        Rotation::R0 => (x, y),
        Rotation::R90 => (-y, x),
        Rotation::R180 => (-x, -y),
        Rotation::R270 => (y, -x),
    }
}

fn ui_weak_grid_color(_painter: &Painter) -> Color32 {
    Color32::from_gray(90).gamma_multiply(0.6)
}

/// Draw a component symbol centered on the origin; `to_screen` maps local
/// (fractional grid) coordinates to screen positions.
fn draw_symbol(
    painter: &Painter,
    to_screen: &dyn Fn(f32, f32) -> Pos2,
    kind: ComponentKind,
    color: Color32,
) {
    let stroke = Stroke::new(1.5, color);
    let line = |a: (f32, f32), b: (f32, f32)| {
        painter.line_segment([to_screen(a.0, a.1), to_screen(b.0, b.1)], stroke);
    };
    // Screen-space radius of a circle given its radius in grid units:
    // computed through the transform so it tracks zoom.
    let circle = |center: (f32, f32), r: f32| {
        let c = to_screen(center.0, center.1);
        let edge = to_screen(center.0 + r, center.1);
        painter.circle_stroke(c, c.distance(edge), stroke);
    };
    match kind {
        ComponentKind::Resistor => {
            line((-3.0, 0.0), (-2.0, 0.0));
            line((2.0, 0.0), (3.0, 0.0));
            let r = Rect::from_two_pos(to_screen(-2.0, -0.5), to_screen(2.0, 0.5));
            painter.rect_stroke(r, 0, stroke, egui::StrokeKind::Outside);
        }
        ComponentKind::Capacitor => {
            line((-3.0, 0.0), (-0.4, 0.0));
            line((-0.4, -1.0), (-0.4, 1.0));
            line((0.4, -1.0), (0.4, 1.0));
            line((0.4, 0.0), (3.0, 0.0));
        }
        ComponentKind::Inductor => {
            // Four semicircular bumps from -3 to 3, bulging upward.
            let mut pts = Vec::new();
            for bump in 0..4 {
                let cx = -2.25 + bump as f32 * 1.5;
                for i in 0..=8 {
                    let theta = std::f32::consts::PI * (1.0 - i as f32 / 8.0);
                    pts.push(to_screen(cx + 0.75 * theta.cos(), -0.75 * theta.sin()));
                }
            }
            painter.add(egui::Shape::line(pts, stroke));
        }
        ComponentKind::VoltageSource => {
            line((0.0, -3.0), (0.0, -1.5));
            line((0.0, 1.5), (0.0, 3.0));
            circle((0.0, 0.0), 1.5);
            // Plus (top) and minus (bottom).
            line((-0.35, -0.75), (0.35, -0.75));
            line((0.0, -1.1), (0.0, -0.4));
            line((-0.35, 0.75), (0.35, 0.75));
        }
        ComponentKind::CurrentSource => {
            line((0.0, -3.0), (0.0, -1.5));
            line((0.0, 1.5), (0.0, 3.0));
            circle((0.0, 0.0), 1.5);
            // Upward arrow inside.
            line((0.0, 1.0), (0.0, -1.0));
            line((0.0, -1.0), (-0.35, -0.5));
            line((0.0, -1.0), (0.35, -0.5));
        }
        ComponentKind::Ground => {
            line((0.0, 0.0), (0.0, 1.0));
            line((-1.0, 1.0), (1.0, 1.0));
            line((-0.6, 1.4), (0.6, 1.4));
            line((-0.25, 1.8), (0.25, 1.8));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn route_is_straight_when_points_share_an_axis() {
        let mut e = Editor::default();
        e.commit_route((0, 0), (5, 0));
        e.commit_route((5, 0), (5, -3));
        let wires: Vec<_> = e
            .schematic
            .wires()
            .iter()
            .map(|w| (w.start, w.end))
            .collect();
        assert_eq!(wires, vec![((0, 0), (5, 0)), ((5, 0), (5, -3))]);
    }

    #[test]
    fn diagonal_route_becomes_horizontal_then_vertical_l() {
        let mut e = Editor::default();
        e.commit_route((0, 0), (4, 3));
        let wires: Vec<_> = e
            .schematic
            .wires()
            .iter()
            .map(|w| (w.start, w.end))
            .collect();
        assert_eq!(wires, vec![((0, 0), (4, 0)), ((4, 0), (4, 3))]);
    }

    #[test]
    fn route_to_same_point_adds_nothing() {
        let mut e = Editor::default();
        e.commit_route((2, 2), (2, 2));
        assert!(e.schematic.wires().is_empty());
    }
}

#[cfg(test)]
mod undo_tests {
    use super::*;

    #[test]
    fn undo_and_redo_round_trip() {
        let mut e = Editor::default();
        assert!(!e.can_undo() && !e.can_redo());
        e.push_undo();
        let id = e.schematic.add_component(ComponentKind::Resistor, (0, 0));
        assert!(e.can_undo() && !e.can_redo());

        e.undo();
        assert!(e.schematic.components().is_empty());
        assert!(e.can_redo());

        e.redo();
        assert_eq!(e.schematic.components().len(), 1);
        assert!(e.schematic.component(id).is_some());
    }

    #[test]
    fn new_mutation_clears_redo_history() {
        let mut e = Editor::default();
        e.push_undo();
        e.schematic.add_component(ComponentKind::Resistor, (0, 0));
        e.undo();
        assert!(e.can_redo());

        e.push_undo();
        e.schematic.add_component(ComponentKind::Capacitor, (10, 0));
        assert!(!e.can_redo());
    }

    #[test]
    fn wire_route_is_undoable() {
        let mut e = Editor::default();
        e.commit_route((0, 0), (4, 3));
        assert_eq!(e.schematic.wires().len(), 2);
        e.undo();
        assert!(e.schematic.wires().is_empty());
        e.redo();
        assert_eq!(e.schematic.wires().len(), 2);
    }

    #[test]
    fn dialog_edit_is_undoable_and_noops_do_not_push() {
        let mut e = Editor::default();
        let id = e.schematic.add_component(ComponentKind::Resistor, (0, 0));
        let dialog = |designator: &str, value: &str| EditDialog {
            id,
            designator: designator.to_string(),
            value: value.to_string(),
            show_value: true,
            source: None,
            first_frame: false,
        };

        // Unchanged fields record nothing.
        e.apply_edit_dialog(dialog("R1", "1k"));
        assert!(!e.can_undo());

        e.apply_edit_dialog(dialog("RLOAD", "2k"));
        assert_eq!(e.schematic.component(id).unwrap().designator, "RLOAD");
        assert_eq!(e.schematic.component(id).unwrap().value, "2k");
        e.undo();
        assert_eq!(e.schematic.component(id).unwrap().designator, "R1");
        assert_eq!(e.schematic.component(id).unwrap().value, "1k");
        e.redo();
        assert_eq!(e.schematic.component(id).unwrap().value, "2k");
    }

    #[test]
    fn replace_schematic_clears_history() {
        let mut e = Editor::default();
        e.push_undo();
        e.schematic.add_component(ComponentKind::Resistor, (0, 0));
        e.replace_schematic(Schematic::new());
        assert!(!e.can_undo() && !e.can_redo());
    }

    #[test]
    fn undo_history_is_capped() {
        let mut e = Editor::default();
        for i in 0..(UNDO_LIMIT + 5) {
            e.push_undo();
            e.schematic
                .add_component(ComponentKind::Resistor, (i as i32, 0));
        }
        assert_eq!(e.undo.len(), UNDO_LIMIT);
        while e.can_undo() {
            e.undo();
        }
        assert_eq!(e.schematic.components().len(), 5);
    }
}
