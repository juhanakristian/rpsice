//! Schematic editor canvas: grid, pan/zoom, placement, wiring, editing.
//!
//! Tools: `Select` (click / marquee / drag-move / rotate / delete /
//! double-click to edit), `Place(kind)` (ghost follows the snapped cursor,
//! click places, Esc or right-click cancels), `Wire` (click-to-click
//! Manhattan segments, double-click or Esc ends the chain), and `Label`
//! (names the net under a wire/pin).

use std::collections::{HashMap, HashSet};

use egui::{Color32, Key, Painter, PointerButton, Pos2, Rect, Sense, Stroke, Vec2};
use rspice::models::ModelStore;
use rspice::schematic::labels;
use rspice::schematic::nets::{Net, NetMap, compute_nets, net_names, net_point};
use rspice::schematic::{
    Component, ComponentKind, GridPos, PulseParams, Rotation, Schematic, SinParams, Waveform,
    WireEnd,
};
use rspice::sim::RawFile;

/// Screen pixels per grid cell at zoom 1.0.
const GRID_PX: f32 = 10.0;
/// Side length of a square toolbar button.
const TOOL_BUTTON_PX: f32 = 30.0;
const MIN_ZOOM: f32 = 0.2;
const MAX_ZOOM: f32 = 12.0;
/// Maximum snapshot depth for undo.
const UNDO_LIMIT: usize = 200;
/// Grid distance from a wire endpoint that starts an endpoint drag.
const WIRE_ENDPOINT_TOL: f32 = 0.5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tool {
    Select,
    Place(ComponentKind),
    Wire,
    Label,
}

enum Drag {
    /// Moving the selection: original positions + drag start (world) and
    /// the schematic state before the drag (committed as one undo step).
    Move {
        start: (f32, f32),
        originals: Vec<(u64, GridPos)>,
        before: Schematic,
    },
    /// Moving one net label; `original` is its pre-drag position.
    MoveLabel {
        id: u64,
        original: GridPos,
        before: Schematic,
    },
    /// Dragging one wire endpoint.
    ResizeWire {
        id: u64,
        end: WireEnd,
        original: GridPos,
        before: Schematic,
    },
    /// Translating a whole wire segment.
    TranslateWire {
        id: u64,
        start: (f32, f32),
        originals: (GridPos, GridPos),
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

/// Model and instance parameters of a non-linear device.
struct DeviceEdit {
    kind: ComponentKind,
    model: String,
    area: String,
    width: String,
    length: String,
    multiplier: String,
}

impl DeviceEdit {
    fn from_component(c: &Component) -> Self {
        Self {
            kind: c.kind,
            model: c.model.clone(),
            area: c.area.clone(),
            width: c.width.clone(),
            length: c.length.clone(),
            multiplier: c.multiplier.clone(),
        }
    }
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
    device: Option<DeviceEdit>,
    /// Lowest and highest output voltage of an op-amp.
    output_limits: Option<[String; 2]>,
    first_frame: bool,
}

struct LabelDialog {
    /// `None` when creating a label, `Some` when renaming.
    id: Option<u64>,
    pos: GridPos,
    name: String,
    first_frame: bool,
    error: Option<String>,
}

/// Operating-point values drawn over the schematic.
#[derive(Debug, Clone, Default)]
pub struct OpAnnotations {
    pub node_voltage: HashMap<String, f64>,
    pub source_current: HashMap<String, f64>,
}

impl OpAnnotations {
    pub fn from_rawfile(raw: &RawFile) -> Self {
        Self {
            node_voltage: raw.node_voltages(),
            source_current: raw.branch_currents(),
        }
    }
}

pub struct Editor {
    pub schematic: Schematic,
    tool: Tool,
    selection: HashSet<u64>,
    /// Pan offset in screen pixels.
    pan: Vec2,
    zoom: f32,
    place_rotation: Rotation,
    place_mirrored: bool,
    drag: Option<Drag>,
    dialog: Option<EditDialog>,
    models_request: Option<String>,
    /// Grid coordinates under the cursor, for the status hint.
    hover: Option<GridPos>,
    /// In-progress wire chain anchor (Wire tool).
    wire_anchor: Option<GridPos>,
    wire_selection: HashSet<u64>,
    label_selection: HashSet<u64>,
    label_dialog: Option<LabelDialog>,
    op_annotations: Option<OpAnnotations>,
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
            place_mirrored: false,
            drag: None,
            dialog: None,
            models_request: None,
            hover: None,
            wire_anchor: None,
            wire_selection: HashSet::new(),
            label_selection: HashSet::new(),
            label_dialog: None,
            op_annotations: None,
            undo: Vec::new(),
            redo: Vec::new(),
        }
    }
}

impl Editor {
    /// Render toolbar + canvas; called inside the central panel.
    pub fn ui(&mut self, ui: &mut egui::Ui, models: &ModelStore) {
        self.toolbar(ui);
        ui.separator();
        egui::Panel::bottom("editor_status_bar").show(ui, |ui| self.status_bar(ui));
        self.canvas(ui);
        self.edit_dialog(ui.ctx(), models);
        self.label_dialog(ui.ctx());
    }

    fn status_bar(&self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let tool = match self.tool {
                Tool::Select => "Select".to_string(),
                Tool::Place(kind) => format!("Place {}", kind.name()),
                Tool::Wire => "Wire".to_string(),
                Tool::Label => "Label".to_string(),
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
            if self.tool == Tool::Label {
                ui.separator();
                ui.label("click a wire or pin to name a net");
            }
        });
    }

    /// Replace (or clear) the operating-point overlay.
    pub fn set_op_annotations(&mut self, annotations: Option<OpAnnotations>) {
        self.op_annotations = annotations;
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
        self.label_selection.clear();
        self.drag = None;
        self.dialog = None;
        self.label_dialog = None;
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
            self.tool_button(ui, Tool::Select, "Select (V)");
            ui.separator();
            for kind in ComponentKind::ALL {
                self.tool_button(ui, Tool::Place(kind), kind.name());
            }
            ui.separator();
            self.tool_button(ui, Tool::Wire, "Wire (W)");
            self.tool_button(ui, Tool::Label, "Net label (L)");
            ui.separator();
            let hint = match self.tool {
                Tool::Select => {
                    "drag: move/resize wires · marquee on empty · R rotate · F flip · Del delete · dbl-click edit"
                }
                Tool::Place(_) => "click: place · R rotate · F flip · Esc/right-click: cancel",
                Tool::Wire => "click: vertex · double-click: end · Esc: cancel",
                Tool::Label => "click a wire/pin to name it · dbl-click a label to rename",
            };
            // Right side first, so a long hint truncates instead of pushing the
            // view controls out of the panel.
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Reset view").clicked() {
                    self.pan = Vec2::ZERO;
                    self.zoom = 1.0;
                }
                ui.label(format!("{:.0}%", self.zoom * 100.0));
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.add(egui::Label::new(hint).truncate());
                });
            });
        });
    }

    /// Icon button that activates `tool`; `name` is its tooltip and
    /// accessibility label.
    fn tool_button(&mut self, ui: &mut egui::Ui, tool: Tool, name: &str) {
        let selected = self.tool == tool;
        let (rect, response) = ui.allocate_exact_size(Vec2::splat(TOOL_BUTTON_PX), Sense::click());
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::WidgetType::Button, ui.is_enabled(), selected, name)
        });
        if ui.is_rect_visible(rect) {
            let visuals = ui.style().interact_selectable(&response, selected);
            if selected || response.hovered() || response.has_focus() {
                ui.painter().rect(
                    rect,
                    visuals.corner_radius,
                    visuals.weak_bg_fill,
                    visuals.bg_stroke,
                    egui::StrokeKind::Inside,
                );
            }
            draw_tool_icon(ui.painter(), rect.shrink(3.0), tool, visuals.text_color());
        }
        if response.on_hover_text(name).clicked() {
            self.tool = tool;
        }
    }

    /// Flip the part being placed, or the selected ones, top to bottom.
    fn flip(&mut self) {
        match self.tool {
            Tool::Place(_) => {
                self.place_mirrored = !self.place_mirrored;
                self.place_rotation = self.place_rotation.inverse();
            }
            Tool::Select if !self.selection.is_empty() => {
                self.push_undo();
                for &id in &self.selection {
                    if let Some(c) = self.schematic.component_mut(id) {
                        c.flip();
                    }
                }
            }
            _ => {}
        }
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
                    Tool::Label => self.tool = Tool::Select,
                    Tool::Select => {
                        self.selection.clear();
                        self.wire_selection.clear();
                        self.label_selection.clear();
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
            if ctx.input(|i| i.key_pressed(Key::L)) {
                self.tool = Tool::Label;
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
                    Tool::Wire | Tool::Label => {}
                }
            }
            if ctx.input(|i| i.key_pressed(Key::F)) {
                self.flip();
            }
            if ctx.input(|i| i.key_pressed(Key::Delete) || i.key_pressed(Key::Backspace))
                && (!self.selection.is_empty()
                    || !self.wire_selection.is_empty()
                    || !self.label_selection.is_empty())
            {
                self.push_undo();
                self.schematic.remove_components(&self.selection);
                self.schematic.remove_wires(&self.wire_selection);
                self.schematic.remove_labels(&self.label_selection);
                self.selection.clear();
                self.wire_selection.clear();
                self.label_selection.clear();
            }
        }

        // --- Primary-button drags (Select tool) ---
        if self.tool == Tool::Select {
            if response.drag_started_by(PointerButton::Primary)
                && let Some(start_screen) = response.interact_pointer_pos()
            {
                let start = self.screen_to_world(rect, start_screen);
                self.drag = if let Some(hit) = self.schematic.component_at(start) {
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
                } else if let Some(id) = self.label_at(start, 0.8) {
                    if !self.label_selection.contains(&id) {
                        self.label_selection = HashSet::from([id]);
                        self.selection.clear();
                        self.wire_selection.clear();
                    }
                    let original = self.schematic.label(id).map(|l| l.pos).unwrap_or((0, 0));
                    Some(Drag::MoveLabel {
                        id,
                        original,
                        before: self.schematic.clone(),
                    })
                } else if let Some(id) = self.schematic.wire_at(start, 0.4) {
                    if !self.wire_selection.contains(&id) {
                        self.wire_selection = HashSet::from([id]);
                        self.selection.clear();
                        self.label_selection.clear();
                    }
                    let wire = self.schematic.wire(id).copied().expect("hit wire");
                    let before = self.schematic.clone();
                    match self.wire_end_at(id, start) {
                        Some(end) => {
                            let original = match end {
                                WireEnd::Start => wire.start,
                                WireEnd::End => wire.end,
                            };
                            Some(Drag::ResizeWire {
                                id,
                                end,
                                original,
                                before,
                            })
                        }
                        None => Some(Drag::TranslateWire {
                            id,
                            start,
                            originals: (wire.start, wire.end),
                            before,
                        }),
                    }
                } else {
                    Some(Drag::Marquee { start })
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
            if response.dragged_by(PointerButton::Primary)
                && let Some(cur_screen) = response.interact_pointer_pos()
                && let Some(Drag::MoveLabel { id, .. }) = &self.drag
            {
                let p = snap(self.screen_to_world(rect, cur_screen));
                if let Some(label) = self.schematic.label_mut(*id) {
                    label.pos = p;
                }
            }
            if response.dragged_by(PointerButton::Primary)
                && let Some(cur_screen) = response.interact_pointer_pos()
                && let Some(drag) = &self.drag
            {
                let world = self.screen_to_world(rect, cur_screen);
                match drag {
                    Drag::ResizeWire { id, end, .. } => {
                        self.schematic.move_wire_endpoint(*id, *end, snap(world));
                    }
                    Drag::TranslateWire {
                        id,
                        start,
                        originals,
                        ..
                    } => {
                        let delta = (
                            (world.0 - start.0).round() as i32,
                            (world.1 - start.1).round() as i32,
                        );
                        self.schematic.set_wire_span(
                            *id,
                            (originals.0.0 + delta.0, originals.0.1 + delta.1),
                            (originals.1.0 + delta.0, originals.1.1 + delta.1),
                        );
                    }
                    _ => {}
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
                            let found_labels: Vec<u64> = self
                                .schematic
                                .labels()
                                .iter()
                                .filter(|l| {
                                    l.pos.0 as f32 >= lo.0
                                        && (l.pos.0 as f32) <= hi.0
                                        && l.pos.1 as f32 >= lo.1
                                        && (l.pos.1 as f32) <= hi.1
                                })
                                .map(|l| l.id)
                                .collect();
                            let shift = ctx.input(|i| i.modifiers.shift);
                            if shift {
                                self.selection.extend(found);
                                self.wire_selection.extend(found_wires);
                                self.label_selection.extend(found_labels);
                            } else {
                                self.selection = found.into_iter().collect();
                                self.wire_selection = found_wires.into_iter().collect();
                                self.label_selection = found_labels.into_iter().collect();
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
                    Some(Drag::MoveLabel {
                        id,
                        original,
                        before,
                    }) => {
                        let moved = self.schematic.label(id).is_some_and(|l| l.pos != original);
                        if moved {
                            self.record_undo(before);
                        }
                    }
                    Some(Drag::ResizeWire {
                        id,
                        end,
                        original,
                        before,
                    }) => {
                        let moved = self.schematic.wire(id).is_some_and(|w| match end {
                            WireEnd::Start => w.start,
                            WireEnd::End => w.end,
                        } != original);
                        if moved {
                            self.record_undo(before);
                        }
                    }
                    Some(Drag::TranslateWire {
                        id,
                        originals,
                        before,
                        ..
                    }) => {
                        let moved = self
                            .schematic
                            .wire(id)
                            .is_some_and(|w| (w.start, w.end) != originals);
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
                    let c = self.schematic.component_mut(id).unwrap();
                    c.rotation = self.place_rotation;
                    c.mirrored = self.place_mirrored;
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
                Tool::Label => {
                    let p = snap(world);
                    if let Some(id) = self.label_at(world, 0.8) {
                        if let Some(label) = self.schematic.label(id) {
                            self.label_dialog = Some(LabelDialog {
                                id: Some(id),
                                pos: label.pos,
                                name: label.name.clone(),
                                first_frame: true,
                                error: None,
                            });
                        }
                    } else if self.attachable(p) {
                        self.label_dialog = Some(LabelDialog {
                            id: None,
                            pos: p,
                            name: String::new(),
                            first_frame: true,
                            error: None,
                        });
                    }
                }
                Tool::Select => {
                    let shift = ctx.input(|i| i.modifiers.shift);
                    if let Some(hit) = self.schematic.component_at(world) {
                        if shift {
                            if !self.selection.insert(hit) {
                                self.selection.remove(&hit);
                            }
                        } else {
                            self.selection = HashSet::from([hit]);
                            self.wire_selection.clear();
                            self.label_selection.clear();
                        }
                    } else if let Some(id) = self.label_at(world, 0.8) {
                        if shift {
                            if !self.label_selection.insert(id) {
                                self.label_selection.remove(&id);
                            }
                        } else {
                            self.label_selection = HashSet::from([id]);
                            self.selection.clear();
                            self.wire_selection.clear();
                        }
                    } else if let Some(w) = self.schematic.wire_at(world, 0.4) {
                        if shift {
                            if !self.wire_selection.insert(w) {
                                self.wire_selection.remove(&w);
                            }
                        } else {
                            self.wire_selection = HashSet::from([w]);
                            self.selection.clear();
                            self.label_selection.clear();
                        }
                    } else if !shift {
                        self.selection.clear();
                        self.wire_selection.clear();
                        self.label_selection.clear();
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
                    device: (c.kind.is_nonlinear() || c.kind == ComponentKind::OpAmp)
                        .then(|| DeviceEdit::from_component(c)),
                    output_limits: (c.kind == ComponentKind::OpAmp)
                        .then(|| [c.output_min.clone(), c.output_max.clone()]),
                    first_frame: true,
                });
            } else if let Some(id) = self.label_at(world, 0.8)
                && let Some(label) = self.schematic.label(id)
            {
                self.label_dialog = Some(LabelDialog {
                    id: Some(id),
                    pos: label.pos,
                    name: label.name.clone(),
                    first_frame: true,
                    error: None,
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
        // Endpoint handles on selected wires.
        if self.tool == Tool::Select {
            for &id in &self.wire_selection {
                if let Some(w) = self.schematic.wire(id) {
                    for p in [w.start, w.end] {
                        let center = self.world_to_screen(rect, (p.0 as f32, p.1 as f32));
                        painter.rect_filled(
                            Rect::from_center_size(center, Vec2::splat(7.0)),
                            1.0,
                            selected_color,
                        );
                    }
                }
            }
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

        let hovered = self
            .hover
            .and_then(|(x, y)| self.schematic.component_at((x as f32, y as f32)));
        for c in self.schematic.components() {
            let selected = self.selection.contains(&c.id);
            let color = if selected {
                ui.visuals().selection.stroke.color
            } else {
                ui.visuals().text_color()
            };
            self.draw_component(&painter, rect, c, color, false);
            if selected || hovered == Some(c.id) {
                self.draw_pin_names(&painter, rect, c, color);
            }
        }
        // Placement ghost.
        if let Tool::Place(kind) = self.tool
            && let Some(g) = self.hover
        {
            let mut ghost = Component::new(u64::MAX, kind, kind.prefix(), g);
            ghost.rotation = self.place_rotation;
            ghost.mirrored = self.place_mirrored;
            let color = ui.visuals().text_color().gamma_multiply(0.45);
            self.draw_component(&painter, rect, &ghost, color, true);
            self.draw_pin_names(&painter, rect, &ghost, color);
        }
        // Net labels on top of the wires, warning-colored when detached.
        let detached: HashSet<u64> = nets
            .nets
            .iter()
            .filter(|n| n.wires.is_empty() && n.pins.is_empty())
            .flat_map(|n| n.labels.iter().copied())
            .collect();
        for label in self.schematic.labels() {
            let color = if self.label_selection.contains(&label.id) {
                selected_color
            } else if detached.contains(&label.id) {
                ui.visuals().warn_fg_color
            } else {
                wire_color
            };
            let anchor = self.world_to_screen(rect, (label.pos.0 as f32, label.pos.1 as f32));
            painter.circle_filled(anchor, 2.5, color);
            painter.text(
                anchor + Vec2::new(3.0, -5.0),
                egui::Align2::LEFT_BOTTOM,
                &label.name,
                egui::FontId::proportional(13.0),
                color,
            );
        }
        // Label placement ghost.
        if let Tool::Label = self.tool
            && let Some(g) = self.hover
            && self.attachable(g)
        {
            let color = wire_color.gamma_multiply(0.45);
            let anchor = self.world_to_screen(rect, (g.0 as f32, g.1 as f32));
            painter.circle_stroke(anchor, 3.0, Stroke::new(1.5, color));
            painter.text(
                anchor + Vec2::new(3.0, -5.0),
                egui::Align2::LEFT_BOTTOM,
                "label",
                egui::FontId::proportional(13.0),
                color,
            );
        }
        // Operating-point annotations.
        if let Some(op) = &self.op_annotations {
            let color = Color32::from_rgb(110, 170, 255);
            let font = egui::FontId::proportional(12.0);
            let names = net_names(&self.schematic, &nets);
            for (i, net) in nets.nets.iter().enumerate() {
                let Some(name) = names.get(i) else { continue };
                if name.is_empty() || name == "0" {
                    continue;
                }
                let Some(value) = op.node_voltage.get(&name.to_ascii_lowercase()) else {
                    continue;
                };
                let Some(point) = net_point(&self.schematic, net) else {
                    continue;
                };
                let anchor = self.world_to_screen(rect, (point.0 as f32, point.1 as f32));
                painter.text(
                    anchor + Vec2::new(0.0, -6.0),
                    egui::Align2::CENTER_BOTTOM,
                    format!("{}V", crate::format::si(*value)),
                    font.clone(),
                    color,
                );
            }
            for component in self.schematic.components() {
                if !component.kind.is_source() {
                    continue;
                }
                let Some(value) = op
                    .source_current
                    .get(&component.designator.to_ascii_lowercase())
                else {
                    continue;
                };
                // One line below the caption.
                let [_, caption] = text_layout(component);
                let anchor = self.world_to_screen(rect, caption.anchor)
                    + Vec2::new(0.0, (caption.line + 1.0) * TEXT_LINE_PX);
                painter.text(
                    anchor,
                    caption.align,
                    format!("I={}A", crate::format::si(*value)),
                    font.clone(),
                    color,
                );
            }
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

    // --- Wires ---

    /// Endpoint of wire `id` within the resize tolerance of `world`.
    fn wire_end_at(&self, id: u64, world: (f32, f32)) -> Option<WireEnd> {
        let wire = self.schematic.wire(id)?;
        let distance = |p: GridPos| {
            let dx = p.0 as f32 - world.0;
            let dy = p.1 as f32 - world.1;
            (dx * dx + dy * dy).sqrt()
        };
        let (to_start, to_end) = (distance(wire.start), distance(wire.end));
        if to_start <= WIRE_ENDPOINT_TOL && to_start <= to_end {
            Some(WireEnd::Start)
        } else if to_end <= WIRE_ENDPOINT_TOL {
            Some(WireEnd::End)
        } else {
            None
        }
    }

    // --- Net labels ---

    /// Topmost label whose anchor is within `tol` grid units.
    fn label_at(&self, world: (f32, f32), tol: f32) -> Option<u64> {
        self.schematic
            .labels()
            .iter()
            .rev()
            .find(|label| {
                let dx = label.pos.0 as f32 - world.0;
                let dy = label.pos.1 as f32 - world.1;
                (dx * dx + dy * dy).sqrt() <= tol
            })
            .map(|label| label.id)
    }

    /// A label can anchor on a wire (endpoints included) or a component pin.
    fn attachable(&self, p: GridPos) -> bool {
        self.schematic
            .wires()
            .iter()
            .any(|wire| wire.contains_point(p))
            || self
                .schematic
                .components()
                .iter()
                .any(|c| c.pin_positions().contains(&p))
    }

    /// Reject names the dialog must fix inline.
    fn label_name_error(&self, id: Option<u64>, pos: GridPos, name: &str) -> Option<String> {
        if labels::is_reserved_name(name) {
            return Some("name is reserved (0 and net<digits> are auto-assigned)".to_string());
        }
        if !labels::is_valid_name(name) {
            return Some(
                "use letters, digits and underscores, starting with a letter or underscore"
                    .to_string(),
            );
        }
        let map = compute_nets(&self.schematic);
        let Some(net) = net_at(&self.schematic, &map, pos) else {
            // A detached label can still be renamed; new labels must attach.
            return if id.is_some() {
                None
            } else {
                Some("labels must be placed on a wire or pin".to_string())
            };
        };
        if net.pins.iter().any(|&(cid, _)| {
            self.schematic
                .component(cid)
                .is_some_and(|c| c.kind == ComponentKind::Ground)
        }) {
            return Some("the ground net is node 0 and cannot be named".to_string());
        }
        let lower = name.to_ascii_lowercase();
        let conflict = net
            .labels
            .iter()
            .filter(|&&lid| Some(lid) != id)
            .filter_map(|&lid| self.schematic.label(lid))
            .any(|l| l.name.to_ascii_lowercase() != lower);
        if conflict {
            return Some("this net already has a differently named label".to_string());
        }
        None
    }

    /// Apply a validated label edit as one undo step.
    fn commit_label(&mut self, id: Option<u64>, pos: GridPos, name: String) {
        match id {
            Some(id) => {
                let changed = self
                    .schematic
                    .label(id)
                    .is_some_and(|label| label.name != name);
                if changed {
                    self.push_undo();
                    if let Some(label) = self.schematic.label_mut(id) {
                        label.name = name;
                    }
                }
            }
            None => {
                self.push_undo();
                self.schematic.add_label(name, pos);
            }
        }
    }

    fn label_dialog(&mut self, ctx: &egui::Context) {
        let Some(dlg) = &mut self.label_dialog else {
            return;
        };
        let renaming = dlg.id.is_some();
        let mut open = true;
        let mut apply = false;
        let mut cancel = false;
        egui::Window::new(if renaming {
            "Rename net label"
        } else {
            "Name net"
        })
        .collapsible(false)
        .resizable(false)
        .open(&mut open)
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label("Name");
                let edit = ui.text_edit_singleline(&mut dlg.name);
                if dlg.first_frame {
                    edit.request_focus();
                }
            });
            if let Some(error) = &dlg.error {
                ui.label(egui::RichText::new(error).color(Color32::from_rgb(235, 90, 90)));
            }
            dlg.first_frame = false;
            ui.horizontal(|ui| {
                apply = ui.button("OK").clicked() || crate::multiline::confirm_pressed(ctx);
                cancel = ui.button("Cancel").clicked();
            });
        });

        if apply {
            let (id, pos, name) = {
                let dlg = self.label_dialog.as_ref().expect("dialog open");
                (dlg.id, dlg.pos, dlg.name.trim().to_string())
            };
            if let Some(error) = self.label_name_error(id, pos, &name) {
                if let Some(dlg) = &mut self.label_dialog {
                    dlg.error = Some(error);
                }
            } else {
                self.label_dialog = None;
                self.commit_label(id, pos, name);
            }
        } else if cancel || !open {
            self.label_dialog = None;
        }
    }

    #[cfg(test)]
    pub fn open_dialog_for_test(&mut self, id: u64) {
        let c = self.schematic.component(id).unwrap();
        self.dialog = Some(EditDialog {
            id,
            designator: c.designator.clone(),
            value: c.value.clone(),
            show_value: false,
            source: None,
            device: Some(DeviceEdit::from_component(c)),
            output_limits: None,
            first_frame: false,
        });
    }

    #[cfg(test)]
    pub fn dialog_is_open(&self) -> bool {
        self.dialog.is_some()
    }

    /// Model whose card the user asked to see in the Models window, if any.
    pub fn take_models_request(&mut self) -> Option<String> {
        self.models_request.take()
    }

    fn edit_dialog(&mut self, ctx: &egui::Context, models: &ModelStore) {
        let Some(dlg) = &mut self.dialog else { return };
        let EditDialog {
            designator,
            value,
            show_value,
            source,
            device,
            output_limits,
            first_frame,
            ..
        } = dlg;

        // Gain and output limits belong to the ideal op-amp only.
        let real_op_amp = device
            .as_ref()
            .is_some_and(|dev| dev.kind == ComponentKind::OpAmp && !dev.model.is_empty());
        let enter = crate::multiline::confirm_pressed(ctx);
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
                        if *show_value && !real_op_amp {
                            ui.horizontal(|ui| {
                                ui.label(if output_limits.is_some() {
                                    "Gain"
                                } else {
                                    "Value"
                                });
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
                if let Some(dev) = device {
                    ui.horizontal(|ui| {
                        ui.label("Model");
                        let is_op_amp = dev.kind == ComponentKind::OpAmp;
                        let selected = if dev.model.is_empty() {
                            if is_op_amp { "Ideal" } else { "(none)" }
                        } else {
                            &dev.model
                        };
                        egui::ComboBox::from_id_salt("device_model")
                            .selected_text(selected.to_string())
                            .show_ui(ui, |ui| {
                                if is_op_amp {
                                    ui.selectable_value(&mut dev.model, String::new(), "Ideal");
                                }
                                for m in models.compatible(dev.kind) {
                                    ui.selectable_value(&mut dev.model, m.name.clone(), &m.name);
                                }
                            });
                        if ui.button("Edit models…").clicked() {
                            self.models_request = Some(dev.model.clone());
                        }
                    });
                    if matches!(dev.kind, ComponentKind::Nmos | ComponentKind::Pmos) {
                        // VDMOS power parts have no geometry.
                        if !models.get(&dev.model).is_some_and(|m| m.vdmos) {
                            param_row(ui, "Width (W)", &mut dev.width);
                            param_row(ui, "Length (L)", &mut dev.length);
                        }
                        param_row(ui, "Multiplier (M)", &mut dev.multiplier);
                    } else if dev.kind != ComponentKind::OpAmp {
                        param_row(ui, "Area", &mut dev.area);
                    }
                }
                if real_op_amp {
                    ui.weak("Powered through its V+ and V- pins.");
                } else if let Some([min, max]) = output_limits {
                    param_row(ui, "Lowest output (V)", min);
                    param_row(ui, "Highest output (V)", max);
                    ui.weak("Leave both empty for an unlimited output.");
                }
                *first_frame = false;
                ui.horizontal(|ui| {
                    if ui.button("OK").clicked() || enter {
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
        let mut updated = current.clone();
        let designator = dlg.designator.trim();
        if !designator.is_empty() {
            updated.designator = designator.to_string();
        }
        updated.value = dlg.value.trim().to_string();
        if let Some(src) = dlg.source {
            updated.waveform = match src.kind {
                SourceKind::Dc => None,
                SourceKind::Sin => Some(Waveform::Sin(src.sin)),
                SourceKind::Pulse => Some(Waveform::Pulse(src.pulse)),
            };
            updated.ac_amplitude = src.ac.trim().to_string();
        }
        if let Some(dev) = dlg.device {
            updated.model = dev.model.trim().to_string();
            updated.area = dev.area.trim().to_string();
            updated.width = dev.width.trim().to_string();
            updated.length = dev.length.trim().to_string();
            updated.multiplier = dev.multiplier.trim().to_string();
        }
        if let Some([min, max]) = dlg.output_limits {
            updated.output_min = min.trim().to_string();
            updated.output_max = max.trim().to_string();
        }
        if *current == updated {
            return;
        }
        self.push_undo();
        if let Some(c) = self.schematic.component_mut(dlg.id) {
            *c = updated;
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

    fn draw_pin_names(&self, painter: &Painter, rect: Rect, c: &Component, color: Color32) {
        for (name, pos) in pin_name_layout(c) {
            painter.text(
                self.world_to_screen(rect, pos),
                egui::Align2::CENTER_CENTER,
                name,
                egui::FontId::proportional(11.0),
                color,
            );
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
            let (rx, ry) = rot(c.rotation, lx, if c.mirrored { -ly } else { ly });
            self.world_to_screen(rect, (c.pos.0 as f32 + rx, c.pos.1 as f32 + ry))
        };
        draw_symbol(painter, &to_screen, c.kind, color);
        if c.has_supply_pins() {
            let stroke = Stroke::new(1.5, color);
            for (from, to) in [(-1.0, -3.0), (1.0, 3.0)] {
                painter.line_segment([to_screen(0.0, from), to_screen(0.0, to)], stroke);
            }
        }

        // Pin terminals.
        for (px, py) in c.pin_positions() {
            painter.circle_filled(
                self.world_to_screen(rect, (px as f32, py as f32)),
                2.5,
                color,
            );
        }

        if !ghost && c.kind != ComponentKind::Ground {
            let font = egui::FontId::proportional(12.0);
            let texts = [
                (c.designator.clone(), color),
                (c.caption(), color.gamma_multiply(0.8)),
            ];
            for (slot, (text, color)) in text_layout(c).into_iter().zip(texts) {
                let pos = self.world_to_screen(rect, slot.anchor)
                    + Vec2::new(0.0, slot.line * TEXT_LINE_PX);
                painter.text(pos, slot.align, text, font.clone(), color);
            }
        }
    }
}

/// Height of one line of component text; it doesn't scale with zoom.
const TEXT_LINE_PX: f32 = 14.0;

/// Where a line of component text goes.
#[derive(Debug, Clone, Copy, PartialEq)]
struct TextSlot {
    anchor: (f32, f32),
    align: egui::Align2,
    /// Vertical shift in text lines.
    line: f32,
}

/// Places for the designator and caption, on sides of the symbol without
/// pins so that wires don't run through the text.
fn text_layout(c: &Component) -> [TextSlot; 2] {
    use egui::Align2;
    let slot = |anchor, align, line| TextSlot {
        anchor,
        align,
        line,
    };
    let pos = (c.pos.0 as f32, c.pos.1 as f32);
    let (min, max) = c.bounds();
    let (left, top) = (min.0 as f32, min.1 as f32 - 0.2);
    let bottom = max.1 as f32 + 0.3;

    let pins = c.pin_positions();
    let above = pins.iter().any(|p| p.0 == c.pos.0 && p.1 < c.pos.1);
    let below = pins.iter().any(|p| p.0 == c.pos.0 && p.1 > c.pos.1);
    let on_left = pins.iter().any(|p| p.1 == c.pos.1 && p.0 < c.pos.0);
    let on_right = pins.iter().any(|p| p.1 == c.pos.1 && p.0 > c.pos.0);

    // Half the width of the drawn body when its pins point up and down.
    let side = match c.kind {
        ComponentKind::Resistor
        | ComponentKind::Capacitor
        | ComponentKind::Inductor
        | ComponentKind::Diode => 1.5,
        _ => 2.4,
    };
    if c.has_supply_pins() && above && below {
        // Output to a side, supplies above and below: beside the V- or V+
        // lead, on the output side.
        let (x, bottom_align, top_align) = if on_right {
            (pos.0 + 0.6, Align2::LEFT_BOTTOM, Align2::LEFT_TOP)
        } else {
            (pos.0 - 0.6, Align2::RIGHT_BOTTOM, Align2::RIGHT_TOP)
        };
        return [
            slot((x, pos.1 - 1.4), bottom_align, 0.0),
            slot((x, pos.1 + 1.4), top_align, 0.0),
        ];
    }
    if c.has_supply_pins() {
        // Output up or down, supplies on both sides: beside the output.
        return if below {
            [
                slot((pos.0 + 1.4, pos.1 + 0.3), Align2::LEFT_TOP, 0.0),
                slot((pos.0 + 1.4, pos.1 + 0.3), Align2::LEFT_TOP, 1.0),
            ]
        } else {
            [
                slot((pos.0 + 1.4, pos.1 - 0.3), Align2::LEFT_BOTTOM, -1.0),
                slot((pos.0 + 1.4, pos.1 - 0.3), Align2::LEFT_BOTTOM, 0.0),
            ]
        };
    }
    match (above, below) {
        // In the corners the triangle leaves free on its output side.
        (false, false) if c.kind == ComponentKind::OpAmp => {
            let (x, bottom_align, top_align) = if on_right {
                (pos.0 + 0.5, Align2::LEFT_BOTTOM, Align2::LEFT_TOP)
            } else {
                (pos.0 - 0.5, Align2::RIGHT_BOTTOM, Align2::RIGHT_TOP)
            };
            [
                slot((x, pos.1 - 1.4), bottom_align, 0.0),
                slot((x, pos.1 + 1.4), top_align, 0.0),
            ]
        }
        (false, false) => [
            slot((left, top), Align2::LEFT_BOTTOM, 0.0),
            slot((left, bottom), Align2::LEFT_TOP, 0.0),
        ],
        _ if !on_right => [
            slot((pos.0 + side, pos.1), Align2::LEFT_BOTTOM, 0.0),
            slot((pos.0 + side, pos.1), Align2::LEFT_TOP, 0.0),
        ],
        _ if !on_left => [
            slot((pos.0 - side, pos.1), Align2::RIGHT_BOTTOM, 0.0),
            slot((pos.0 - side, pos.1), Align2::RIGHT_TOP, 0.0),
        ],
        // Pins on three sides: stack both lines on the free one.
        (true, _) => [
            slot((left, bottom), Align2::LEFT_TOP, 0.0),
            slot((left, bottom), Align2::LEFT_TOP, 1.0),
        ],
        (false, true) => [
            slot((left, top), Align2::LEFT_BOTTOM, -1.0),
            slot((left, top), Align2::LEFT_BOTTOM, 0.0),
        ],
    }
}

/// Pin names of a non-linear device, each beside the outer end of its lead:
/// above horizontal leads and left of vertical ones, away from the text of
/// [`text_layout`].
fn pin_name_layout(c: &Component) -> Vec<(&'static str, (f32, f32))> {
    let mut pins = c.pin_positions();
    // Beside the lead: left of or above it, but away from an op-amp's output,
    // where its name goes.
    let mut beside = -0.8;
    let names = if c.has_supply_pins() {
        let output = pins[2];
        if output.0 < c.pos.0 || output.1 < c.pos.1 {
            beside = 0.8;
        }
        // The symbol itself shows which input is which.
        pins.drain(..3);
        &["V+", "V-"]
    } else {
        c.kind.pin_names()
    };
    names
        .iter()
        .zip(pins)
        .map(|(&name, pin)| {
            let (dx, dy) = ((pin.0 - c.pos.0) as f32, (pin.1 - c.pos.1) as f32);
            let offset = if dy == 0.0 {
                (dx - 0.5 * dx.signum(), beside)
            } else {
                (beside, dy - 0.5 * dy.signum())
            };
            (name, (c.pos.0 as f32 + offset.0, c.pos.1 as f32 + offset.1))
        })
        .collect()
}

/// Net containing a point (wire interior or coincident pin), if any.
fn net_at<'a>(s: &Schematic, map: &'a NetMap, pos: GridPos) -> Option<&'a Net> {
    map.nets.iter().find(|net| {
        net.wires
            .iter()
            .any(|&wid| s.wire(wid).is_some_and(|w| w.contains_point(pos)))
            || net.pins.iter().any(|&(cid, pidx)| {
                s.component(cid)
                    .and_then(|c| c.pin_positions().get(pidx).copied())
                    == Some(pos)
            })
    })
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

/// Draw a toolbar icon fitted into the square `rect`. Component tools reuse
/// the schematic symbols so the toolbar always matches the canvas.
fn draw_tool_icon(painter: &Painter, rect: Rect, tool: Tool, color: Color32) {
    let stroke = Stroke::new(1.5, color);
    // Position from fractions of the icon area.
    let at = |x: f32, y: f32| rect.min + Vec2::new(x, y) * rect.size();
    match tool {
        Tool::Place(kind) => {
            let (min, max) = kind.bounds();
            let (w, h) = ((max.0 - min.0) as f32, (max.1 - min.1) as f32);
            // Capped so the small ground symbol isn't blown up.
            let scale = (rect.width() / w.max(h)).min(7.0);
            let mid = Vec2::new((min.0 + max.0) as f32, (min.1 + max.1) as f32) / 2.0;
            let to_screen = |x: f32, y: f32| rect.center() + (Vec2::new(x, y) - mid) * scale;
            draw_symbol(painter, &to_screen, kind, color);
        }
        Tool::Select => {
            // Mouse pointer.
            let points = vec![
                at(0.25, 0.08),
                at(0.25, 0.78),
                at(0.42, 0.63),
                at(0.54, 0.92),
                at(0.66, 0.87),
                at(0.54, 0.58),
                at(0.77, 0.58),
            ];
            painter.add(egui::Shape::closed_line(points, stroke));
        }
        Tool::Wire => {
            // Manhattan route between two terminals.
            let points = vec![at(0.12, 0.8), at(0.5, 0.8), at(0.5, 0.2), at(0.88, 0.2)];
            painter.circle_filled(points[0], 2.5, color);
            painter.circle_filled(points[3], 2.5, color);
            painter.add(egui::Shape::line(points, stroke));
        }
        Tool::Label => {
            // Tag with a hole at its pointed end.
            let points = vec![
                at(0.05, 0.5),
                at(0.3, 0.24),
                at(0.95, 0.24),
                at(0.95, 0.76),
                at(0.3, 0.76),
            ];
            painter.add(egui::Shape::closed_line(points, stroke));
            painter.circle_filled(at(0.33, 0.5), 1.8, color);
        }
    }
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
    // Filled arrowhead of unit length; `dir` is a unit vector.
    let arrow = |tip: (f32, f32), dir: (f32, f32)| {
        let base = (tip.0 - dir.0, tip.1 - dir.1);
        let side = (-dir.1 * 0.5, dir.0 * 0.5);
        painter.add(egui::Shape::convex_polygon(
            vec![
                to_screen(tip.0, tip.1),
                to_screen(base.0 + side.0, base.1 + side.1),
                to_screen(base.0 - side.0, base.1 - side.1),
            ],
            color,
            Stroke::NONE,
        ));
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
        ComponentKind::OpAmp => {
            line((-2.0, -2.0), (-2.0, 2.0));
            line((-2.0, -2.0), (2.0, 0.0));
            line((-2.0, 2.0), (2.0, 0.0));
            line((-3.0, -1.0), (-2.0, -1.0));
            line((-3.0, 1.0), (-2.0, 1.0));
            line((2.0, 0.0), (3.0, 0.0));
            // Inverting input on top, non-inverting below.
            line((-1.6, -1.0), (-1.0, -1.0));
            line((-1.6, 1.0), (-1.0, 1.0));
            line((-1.3, 0.7), (-1.3, 1.3));
        }
        ComponentKind::Diode => {
            line((-3.0, 0.0), (-1.0, 0.0));
            line((-1.0, -1.0), (-1.0, 1.0));
            line((-1.0, -1.0), (1.0, 0.0));
            line((-1.0, 1.0), (1.0, 0.0));
            line((1.0, -1.0), (1.0, 1.0));
            line((1.0, 0.0), (3.0, 0.0));
        }
        ComponentKind::Npn | ComponentKind::Pnp => {
            circle((0.0, 0.0), 2.0);
            line((-3.0, 0.0), (-1.5, 0.0));
            line((-1.5, -1.2), (-1.5, 1.2));
            // Collector (up) and emitter (down).
            line((-1.5, -0.7), (0.0, -1.8));
            line((0.0, -1.8), (0.0, -3.0));
            line((-1.5, 0.7), (0.0, 1.8));
            line((0.0, 1.8), (0.0, 3.0));
            // Emitter arrow: out of the base for NPN, into it for PNP.
            if kind == ComponentKind::Npn {
                arrow((0.0, 1.8), (0.806, 0.591));
            } else {
                arrow((-1.5, 0.7), (-0.806, -0.591));
            }
        }
        ComponentKind::Nmos | ComponentKind::Pmos => {
            // Gate lead and plate.
            line((-3.0, 0.0), (-2.0, 0.0));
            line((-2.0, -1.5), (-2.0, 1.5));
            // Channel segments.
            line((-1.2, -1.5), (-1.2, -0.5));
            line((-1.2, -0.3), (-1.2, 0.3));
            line((-1.2, 0.5), (-1.2, 1.5));
            // Drain (up) and source (down).
            line((-1.2, -1.0), (0.0, -1.0));
            line((0.0, -1.0), (0.0, -3.0));
            line((-1.2, 1.0), (0.0, 1.0));
            line((0.0, 1.0), (0.0, 3.0));
            // Body tied to source.
            line((-1.2, 0.0), (0.0, 0.0));
            line((0.0, 0.0), (0.0, 1.0));
            // Body arrow: towards the channel for N, away from it for P.
            if kind == ComponentKind::Nmos {
                arrow((-1.2, 0.0), (-1.0, 0.0));
            } else {
                arrow((0.0, 0.0), (1.0, 0.0));
            }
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
            device: None,
            output_limits: None,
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
    fn component_text_avoids_the_sides_with_pins() {
        for kind in ComponentKind::ALL {
            if kind == ComponentKind::Ground {
                continue;
            }
            let mut c = Component::new(0, kind, "X1", (0, 0));
            for step in 0..8 {
                c.rotation = c.rotation.cw();
                if step == 4 {
                    c.flip();
                }
                let pins = c.pin_positions();
                for slot in text_layout(&c) {
                    let (x, y) = slot.anchor;
                    let clear = if y == 0.0 {
                        // Beside the body: no pin on that side.
                        pins.iter().all(|p| p.1.abs() == 3 || p.0 as f32 * x <= 0.0)
                    } else {
                        // Above or below: no pin on that side.
                        pins.iter().all(|p| p.0.abs() == 3 || p.1 as f32 * y <= 0.0)
                    };
                    assert!(clear, "{kind:?} {:?} {slot:?}", c.rotation);
                }
            }
        }
    }

    #[test]
    fn pin_names_follow_rotation() {
        let mut q = Component::new(0, ComponentKind::Npn, "Q1", (10, 10));
        assert_eq!(
            pin_name_layout(&q),
            [("C", (9.2, 7.5)), ("B", (7.5, 9.2)), ("E", (9.2, 12.5))]
        );
        q.rotation = q.rotation.cw(); // collector right, base up, emitter left
        assert_eq!(
            pin_name_layout(&q),
            [("C", (12.5, 9.2)), ("B", (9.2, 7.5)), ("E", (7.5, 9.2))]
        );
        let mut u = Component::new(2, ComponentKind::OpAmp, "U1", (0, 0));
        assert!(pin_name_layout(&u).is_empty());
        u.model = "LM358".into();
        assert_eq!(
            pin_name_layout(&u),
            [("V+", (-0.8, -2.5)), ("V-", (-0.8, 2.5))]
        );
        u.rotation = Rotation::R180;
        assert_eq!(
            pin_name_layout(&u),
            [("V+", (0.8, -2.5)), ("V-", (0.8, 2.5))]
        );
        let r = Component::new(1, ComponentKind::Resistor, "R1", (0, 0));
        assert!(pin_name_layout(&r).is_empty());
    }

    #[test]
    fn op_amp_limits_are_applied_and_undoable() {
        let mut e = Editor::default();
        let id = e.schematic.add_component(ComponentKind::OpAmp, (0, 0));
        e.apply_edit_dialog(EditDialog {
            id,
            designator: "U1".to_string(),
            value: "50k".to_string(),
            show_value: true,
            source: None,
            device: None,
            output_limits: Some(["0".to_string(), " 5 ".to_string()]),
            first_frame: false,
        });
        let u = e.schematic.component(id).unwrap();
        assert_eq!([&u.value, &u.output_min, &u.output_max], ["50k", "0", "5"]);
        e.undo();
        assert!(e.schematic.component(id).unwrap().output_max.is_empty());
    }

    #[test]
    fn flip_applies_to_the_selection_and_the_next_part() {
        let mut e = Editor::default();
        let id = e.schematic.add_component(ComponentKind::OpAmp, (0, 0));
        e.flip();
        assert!(!e.can_undo(), "nothing selected");
        e.selection.insert(id);
        e.flip();
        assert!(e.schematic.component(id).unwrap().mirrored);
        e.undo();
        assert!(!e.schematic.component(id).unwrap().mirrored);

        e.tool = Tool::Place(ComponentKind::Npn);
        e.place_rotation = Rotation::R90;
        e.flip();
        assert!(e.place_mirrored);
        assert_eq!(e.place_rotation, Rotation::R270);
    }

    #[test]
    fn device_edits_are_undoable() {
        let mut e = Editor::default();
        let id = e.schematic.add_component(ComponentKind::Nmos, (0, 0));
        let original = e.schematic.component(id).unwrap().clone();
        let dialog = |device: DeviceEdit| EditDialog {
            id,
            designator: "M1".to_string(),
            value: String::new(),
            show_value: false,
            source: None,
            device: Some(device),
            output_limits: None,
            first_frame: false,
        };
        e.apply_edit_dialog(dialog(DeviceEdit::from_component(&original)));
        assert!(!e.can_undo());

        e.apply_edit_dialog(dialog(DeviceEdit {
            kind: ComponentKind::Nmos,
            model: "IRF540".to_string(),
            area: "3".to_string(),
            width: " 200u ".to_string(),
            length: "50u".to_string(),
            multiplier: "2".to_string(),
        }));
        let c = e.schematic.component(id).unwrap();
        assert_eq!(
            [&c.model, &c.area, &c.width, &c.length, &c.multiplier],
            ["IRF540", "3", "200u", "50u", "2"]
        );
        e.undo();
        assert_eq!(e.schematic.component(id), Some(&original));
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

#[cfg(test)]
mod label_tests {
    use super::*;

    fn editor_with_wire() -> Editor {
        let mut editor = Editor::default();
        assert!(editor.schematic.add_wire((0, 0), (10, 0)).is_some());
        editor
    }

    #[test]
    fn label_names_are_validated_inline() {
        let editor = editor_with_wire();
        assert!(
            editor
                .label_name_error(None, (5, 0), "1bad")
                .unwrap()
                .contains("letters")
        );
        assert!(
            editor
                .label_name_error(None, (5, 0), "net2")
                .unwrap()
                .contains("reserved")
        );
        assert!(
            editor
                .label_name_error(None, (50, 50), "out")
                .unwrap()
                .contains("wire or pin")
        );
        assert!(editor.label_name_error(None, (5, 0), "out").is_none());
        assert!(editor.attachable((5, 0)));
        assert!(!editor.attachable((5, 1)));
    }

    #[test]
    fn conflicting_labels_are_rejected_but_same_name_is_allowed() {
        let mut editor = editor_with_wire();
        editor.schematic.add_label("in", (2, 0));
        assert!(editor.label_name_error(None, (8, 0), "out").is_some());
        assert!(editor.label_name_error(None, (8, 0), "IN").is_none());
    }

    #[test]
    fn ground_net_cannot_be_named() {
        let mut editor = Editor::default();
        editor
            .schematic
            .add_component(ComponentKind::Ground, (0, 0));
        assert!(editor.schematic.add_wire((0, 0), (5, 0)).is_some());
        assert!(editor.label_name_error(None, (2, 0), "gnd").is_some());
    }

    #[test]
    fn detached_label_can_still_be_renamed() {
        let mut editor = Editor::default();
        let id = editor.schematic.add_label("old", (40, 40));
        assert!(editor.label_name_error(Some(id), (40, 40), "new").is_none());
    }

    #[test]
    fn commit_label_places_renames_and_undoes() {
        let mut editor = editor_with_wire();
        editor.commit_label(None, (5, 0), "out".to_string());
        assert_eq!(editor.schematic.labels().len(), 1);
        let id = editor.schematic.labels()[0].id;
        assert_eq!(editor.schematic.label(id).unwrap().name, "out");

        editor.undo();
        assert!(editor.schematic.labels().is_empty());
        editor.redo();
        assert_eq!(editor.schematic.labels().len(), 1);

        editor.commit_label(Some(id), (5, 0), "vout".to_string());
        assert_eq!(editor.schematic.label(id).unwrap().name, "vout");
        editor.undo();
        assert_eq!(editor.schematic.label(id).unwrap().name, "out");
    }
}

#[cfg(test)]
mod wire_tests {
    use super::*;

    #[test]
    fn endpoint_hit_testing_prefers_the_near_end() {
        let mut editor = Editor::default();
        let id = editor.schematic.add_wire((0, 0), (5, 0)).unwrap();
        assert_eq!(editor.wire_end_at(id, (0.2, 0.1)), Some(WireEnd::Start));
        assert_eq!(editor.wire_end_at(id, (4.8, 0.0)), Some(WireEnd::End));
        assert_eq!(editor.wire_end_at(id, (2.5, 0.0)), None);
    }

    #[test]
    fn wire_resize_and_translate_are_undoable() {
        let mut editor = Editor::default();
        let id = editor.schematic.add_wire((0, 0), (5, 0)).unwrap();

        let before = editor.schematic.clone();
        assert!(
            editor
                .schematic
                .move_wire_endpoint(id, WireEnd::End, (8, 0))
        );
        editor.record_undo(before);

        let before = editor.schematic.clone();
        assert!(editor.schematic.translate_wire(id, (0, 2)));
        editor.record_undo(before);

        editor.undo();
        assert_eq!(editor.schematic.wire(id).unwrap().end, (8, 0));
        editor.undo();
        assert_eq!(editor.schematic.wire(id).unwrap().end, (5, 0));
    }
}
