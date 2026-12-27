//! Schematic data model: components, positions, rotation.
//!
//! Coordinates are integer grid units (`GridPos`); the editor maps them to
//! screen pixels. World-space hit tests use `f32` grid coordinates so a
//! click anywhere inside a component's bounding box counts, not only exact
//! grid points. The y axis points down (same as screen coordinates), and
//! `Rotation::R90` is a quarter turn clockwise on screen.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

pub mod labels;
pub mod nets;
mod wire;

pub use wire::{Orientation, Wire, WireEnd};

/// Position in grid units.
pub type GridPos = (i32, i32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ComponentKind {
    Resistor,
    Capacitor,
    Inductor,
    VoltageSource,
    CurrentSource,
    Diode,
    Npn,
    Pnp,
    Nmos,
    Pmos,
    /// Ideal op-amp: a fixed gain, optional output limits, no supply pins.
    OpAmp,
    Ground,
}

/// V+ and V- pins of an op-amp with a real part's model, when its output
/// points left or right. They come after the kind's own pins.
const OP_AMP_SUPPLY_PINS: [GridPos; 2] = [(0, -3), (0, 3)];

impl ComponentKind {
    pub const ALL: [ComponentKind; 12] = [
        ComponentKind::Resistor,
        ComponentKind::Capacitor,
        ComponentKind::Inductor,
        ComponentKind::VoltageSource,
        ComponentKind::CurrentSource,
        ComponentKind::Diode,
        ComponentKind::Npn,
        ComponentKind::Pnp,
        ComponentKind::Nmos,
        ComponentKind::Pmos,
        ComponentKind::OpAmp,
        ComponentKind::Ground,
    ];

    /// Human-readable name, shown in the toolbar tooltip and status bar.
    pub fn name(self) -> &'static str {
        match self {
            ComponentKind::Resistor => "Resistor",
            ComponentKind::Capacitor => "Capacitor",
            ComponentKind::Inductor => "Inductor",
            ComponentKind::VoltageSource => "Voltage source",
            ComponentKind::CurrentSource => "Current source",
            ComponentKind::Diode => "Diode",
            ComponentKind::Npn => "NPN transistor",
            ComponentKind::Pnp => "PNP transistor",
            ComponentKind::Nmos => "N-channel MOSFET",
            ComponentKind::Pmos => "P-channel MOSFET",
            ComponentKind::OpAmp => "Op-amp (ideal)",
            ComponentKind::Ground => "Ground",
        }
    }

    /// Designator prefix. Also the SPICE element letter, except for the
    /// op-amp, which the netlist turns into an `E` source.
    pub fn prefix(self) -> &'static str {
        match self {
            ComponentKind::Resistor => "R",
            ComponentKind::Capacitor => "C",
            ComponentKind::Inductor => "L",
            ComponentKind::VoltageSource => "V",
            ComponentKind::CurrentSource => "I",
            ComponentKind::Diode => "D",
            ComponentKind::Npn | ComponentKind::Pnp => "Q",
            ComponentKind::Nmos | ComponentKind::Pmos => "M",
            ComponentKind::OpAmp => "U",
            ComponentKind::Ground => "GND",
        }
    }

    /// Whether the component carries a plain value.
    pub fn has_value(self) -> bool {
        matches!(
            self,
            ComponentKind::Resistor
                | ComponentKind::Capacitor
                | ComponentKind::Inductor
                | ComponentKind::VoltageSource
                | ComponentKind::CurrentSource
                | ComponentKind::OpAmp
        )
    }

    /// Diode, BJT or MOSFET; these use a model instead of a plain value.
    pub fn is_nonlinear(self) -> bool {
        matches!(
            self,
            ComponentKind::Diode
                | ComponentKind::Npn
                | ComponentKind::Pnp
                | ComponentKind::Nmos
                | ComponentKind::Pmos
        )
    }

    /// SPICE pin order (`C B E`, `D G S`, `A K`).
    pub fn pin_names(self) -> &'static [&'static str] {
        match self {
            ComponentKind::Diode => &["A", "K"],
            ComponentKind::Npn | ComponentKind::Pnp => &["C", "B", "E"],
            ComponentKind::Nmos | ComponentKind::Pmos => &["D", "G", "S"],
            _ => &[],
        }
    }

    /// Voltage/current sources take waveform parameters rather than a plain
    /// value.
    pub fn is_source(self) -> bool {
        matches!(
            self,
            ComponentKind::VoltageSource | ComponentKind::CurrentSource
        )
    }

    /// Default value assigned on placement.
    pub fn default_value(self) -> &'static str {
        match self {
            ComponentKind::Resistor => "1k",
            ComponentKind::Capacitor => "1u",
            ComponentKind::Inductor => "1m",
            ComponentKind::VoltageSource => "1",
            ComponentKind::CurrentSource => "1m",
            ComponentKind::Diode
            | ComponentKind::Npn
            | ComponentKind::Pnp
            | ComponentKind::Nmos
            | ComponentKind::Pmos => "",
            // Open-loop gain.
            ComponentKind::OpAmp => "100k",
            ComponentKind::Ground => "",
        }
    }

    /// Bundled model assigned on placement; empty when there is none.
    pub fn default_model(self) -> &'static str {
        match self {
            ComponentKind::Diode => "1N4148",
            ComponentKind::Npn => "2N3904",
            ComponentKind::Pnp => "2N3906",
            ComponentKind::Nmos => "2N7000",
            ComponentKind::Pmos => "IRF9540",
            _ => "",
        }
    }

    /// Unrotated pin offsets in grid units.
    ///
    /// Passives are horizontal, sources vertical, ground's pin is its top.
    pub fn pins(self) -> &'static [GridPos] {
        match self {
            ComponentKind::Resistor | ComponentKind::Capacitor | ComponentKind::Inductor => {
                &[(-3, 0), (3, 0)]
            }
            ComponentKind::VoltageSource | ComponentKind::CurrentSource => &[(0, -3), (0, 3)],
            ComponentKind::Diode => &[(-3, 0), (3, 0)],
            // Collector (or drain), base (or gate), emitter (or source).
            ComponentKind::Npn | ComponentKind::Pnp | ComponentKind::Nmos | ComponentKind::Pmos => {
                &[(0, -3), (-3, 0), (0, 3)]
            }
            // Inverting input, non-inverting input, output.
            ComponentKind::OpAmp => &[(-3, -1), (-3, 1), (3, 0)],
            ComponentKind::Ground => &[(0, 0)],
        }
    }

    /// Unrotated bounding box (min, max) in grid units, used for hit tests
    /// and marquee selection.
    pub fn bounds(self) -> (GridPos, GridPos) {
        match self {
            ComponentKind::Resistor | ComponentKind::Capacitor | ComponentKind::Inductor => {
                ((-3, -1), (3, 1))
            }
            ComponentKind::VoltageSource | ComponentKind::CurrentSource => ((-2, -3), (2, 3)),
            ComponentKind::Diode => ((-3, -1), (3, 1)),
            ComponentKind::Npn | ComponentKind::Pnp | ComponentKind::Nmos | ComponentKind::Pmos => {
                ((-3, -3), (3, 3))
            }
            ComponentKind::OpAmp => ((-3, -2), (3, 2)),
            ComponentKind::Ground => ((-1, 0), (1, 2)),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Rotation {
    #[default]
    R0,
    R90,
    R180,
    R270,
}

impl Rotation {
    /// Rotate a quarter turn clockwise (as seen on screen, y down).
    pub fn cw(self) -> Self {
        match self {
            Rotation::R0 => Rotation::R90,
            Rotation::R90 => Rotation::R180,
            Rotation::R180 => Rotation::R270,
            Rotation::R270 => Rotation::R0,
        }
    }

    /// The rotation that undoes this one.
    pub fn inverse(self) -> Self {
        match self {
            Rotation::R90 => Rotation::R270,
            Rotation::R270 => Rotation::R90,
            unchanged => unchanged,
        }
    }

    /// Apply the rotation to a grid offset. `(1, 0)` turns to `(0, 1)`
    /// (screen-down) under `R90`.
    pub fn apply(self, p: GridPos) -> GridPos {
        let (x, y) = p;
        match self {
            Rotation::R0 => (x, y),
            Rotation::R90 => (-y, x),
            Rotation::R180 => (-x, -y),
            Rotation::R270 => (y, -x),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SinParams {
    pub offset: String,
    pub amplitude: String,
    pub freq: String,
    pub delay: String,
    pub theta: String,
}

impl Default for SinParams {
    fn default() -> Self {
        Self {
            offset: "0".to_string(),
            amplitude: "1".to_string(),
            freq: "1k".to_string(),
            delay: "0".to_string(),
            theta: "0".to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PulseParams {
    pub initial: String,
    pub pulsed: String,
    pub delay: String,
    pub rise: String,
    pub fall: String,
    pub width: String,
    pub period: String,
}

impl Default for PulseParams {
    fn default() -> Self {
        Self {
            initial: "0".to_string(),
            pulsed: "1".to_string(),
            delay: "0".to_string(),
            rise: "1u".to_string(),
            fall: "1u".to_string(),
            width: "1m".to_string(),
            period: "2m".to_string(),
        }
    }
}

/// Time-domain waveform attached to a voltage or current source. Absent
/// means a plain DC value in [`Component::value`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Waveform {
    Sin(SinParams),
    Pulse(PulseParams),
}

impl Waveform {
    /// SPICE source function text, e.g. `SIN(0 1 1k 0 0)`.
    pub fn spice(&self) -> String {
        match self {
            Waveform::Sin(p) => format!(
                "SIN({} {} {} {} {})",
                p.offset.trim(),
                p.amplitude.trim(),
                p.freq.trim(),
                p.delay.trim(),
                p.theta.trim()
            ),
            Waveform::Pulse(p) => format!(
                "PULSE({} {} {} {} {} {} {})",
                p.initial.trim(),
                p.pulsed.trim(),
                p.delay.trim(),
                p.rise.trim(),
                p.fall.trim(),
                p.width.trim(),
                p.period.trim()
            ),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Component {
    pub id: u64,
    pub kind: ComponentKind,
    pub designator: String,
    pub value: String,
    /// Waveform for sources; `None` means pure DC (use `value`).
    #[serde(default)]
    pub waveform: Option<Waveform>,
    /// AC stimulus amplitude for sources; empty means no AC excitation.
    #[serde(default = "default_ac_amplitude")]
    pub ac_amplitude: String,
    /// Non-linear device model name (empty until assigned).
    #[serde(default)]
    pub model: String,
    /// Diode/BJT area.
    #[serde(default = "default_one")]
    pub area: String,
    /// MOSFET width/length/multiplicity.
    #[serde(default = "default_width")]
    pub width: String,
    #[serde(default = "default_length")]
    pub length: String,
    #[serde(default = "default_multiplicity")]
    pub multiplier: String,
    /// Lowest and highest op-amp output voltage; both empty means unlimited.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub output_min: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub output_max: String,
    pub pos: GridPos,
    pub rotation: Rotation,
    /// Mirrored top to bottom, before the rotation.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mirrored: bool,
}

fn default_ac_amplitude() -> String {
    "1".to_string()
}

fn default_one() -> String {
    "1".to_string()
}

fn default_width() -> String {
    "100u".to_string()
}

fn default_length() -> String {
    "100u".to_string()
}

fn default_multiplicity() -> String {
    "1".to_string()
}

impl Component {
    /// A freshly placed component with defaults for its kind.
    pub fn new(id: u64, kind: ComponentKind, designator: impl Into<String>, pos: GridPos) -> Self {
        Self {
            id,
            kind,
            designator: designator.into(),
            value: kind.default_value().to_string(),
            waveform: None,
            ac_amplitude: default_ac_amplitude(),
            model: kind.default_model().to_string(),
            area: default_one(),
            width: default_width(),
            length: default_length(),
            multiplier: default_multiplicity(),
            output_min: String::new(),
            output_max: String::new(),
            pos,
            rotation: Rotation::R0,
            mirrored: false,
        }
    }

    /// Whether this is an op-amp with a real part's model, which is powered
    /// through two extra pins: V+ and V-.
    pub fn has_supply_pins(&self) -> bool {
        self.kind == ComponentKind::OpAmp && !self.model.trim().is_empty()
    }

    /// Flip top to bottom as seen on screen, whatever the rotation.
    pub fn flip(&mut self) {
        self.mirrored = !self.mirrored;
        self.rotation = self.rotation.inverse();
    }

    /// Offset from the component's position of a point of the unrotated
    /// symbol.
    fn oriented(&self, (x, y): GridPos) -> GridPos {
        self.rotation.apply((x, if self.mirrored { -y } else { y }))
    }

    /// Absolute pin positions in grid units.
    pub fn pin_positions(&self) -> Vec<GridPos> {
        let own = self.kind.pins().iter().map(|&p| self.oriented(p));
        own.chain(self.supply_pins().into_iter().flatten())
            .map(|(x, y)| (self.pos.0 + x, self.pos.1 + y))
            .collect()
    }

    /// Offsets of the V+ and V- pins, if there are any. Turning or flipping
    /// the op-amp never swaps them: V+ is on top, or on the right when the
    /// output points up or down.
    fn supply_pins(&self) -> Option<[GridPos; 2]> {
        let turn = match self.rotation {
            Rotation::R0 | Rotation::R180 => Rotation::R0,
            Rotation::R90 | Rotation::R270 => Rotation::R90,
        };
        self.has_supply_pins()
            .then(|| OP_AMP_SUPPLY_PINS.map(|p| turn.apply(p)))
    }

    /// Value/source text as it appears at the end of the netlist line.
    pub fn spice_value(&self) -> String {
        match (&self.waveform, self.kind.is_source()) {
            (Some(waveform), true) => waveform.spice(),
            _ => self.value.clone(),
        }
    }

    /// Text shown next to the symbol: the model of a non-linear device, a
    /// short summary of a source's waveform, or the plain value.
    pub fn caption(&self) -> String {
        if self.kind.is_nonlinear() {
            return self.model.clone();
        }
        if self.kind == ComponentKind::OpAmp {
            let (min, max) = (self.output_min.trim(), self.output_max.trim());
            return if self.has_supply_pins() {
                self.model.clone()
            } else if min.is_empty() && max.is_empty() {
                format!("gain {}", self.value)
            } else {
                format!("{min} to {}", with_unit(max, "V"))
            };
        }
        let unit = if self.kind == ComponentKind::CurrentSource {
            "A"
        } else {
            "V"
        };
        match &self.waveform {
            Some(Waveform::Sin(p)) if self.kind.is_source() => {
                let offset = match p.offset.trim() {
                    "" | "0" => String::new(),
                    offset => format!("{} + ", with_unit(offset, unit)),
                };
                format!(
                    "{offset}{} {} sine",
                    with_unit(&p.amplitude, unit),
                    with_unit(&p.freq, "Hz")
                )
            }
            Some(Waveform::Pulse(p)) if self.kind.is_source() => format!(
                "{} to {} pulse",
                p.initial.trim(),
                with_unit(&p.pulsed, unit)
            ),
            _ => self.value.clone(),
        }
    }

    /// Absolute bounding box (min, max) in grid units.
    pub fn bounds(&self) -> (GridPos, GridPos) {
        let (mut min, mut max) = self.kind.bounds();
        if self.has_supply_pins() {
            (min.1, max.1) = (OP_AMP_SUPPLY_PINS[0].1, OP_AMP_SUPPLY_PINS[1].1);
        }
        let corners = [(min.0, min.1), (max.0, max.1)];
        let rotated: Vec<GridPos> = corners.iter().map(|&c| self.oriented(c)).collect();
        let (mut lo, mut hi) = (rotated[0], rotated[0]);
        for c in &rotated[1..] {
            lo = (lo.0.min(c.0), lo.1.min(c.1));
            hi = (hi.0.max(c.0), hi.1.max(c.1));
        }
        (
            (self.pos.0 + lo.0, self.pos.1 + lo.1),
            (self.pos.0 + hi.0, self.pos.1 + hi.1),
        )
    }

    /// Hit test in fractional grid coordinates.
    pub fn contains_world_point(&self, p: (f32, f32)) -> bool {
        let (min, max) = self.bounds();
        p.0 >= min.0 as f32 && p.0 <= max.0 as f32 && p.1 >= min.1 as f32 && p.1 <= max.1 as f32
    }
}

/// Append `unit` to a SPICE number unless it was typed with it.
fn with_unit(value: &str, unit: &str) -> String {
    let value = value.trim();
    if value
        .to_ascii_lowercase()
        .ends_with(&unit.to_ascii_lowercase())
    {
        value.to_string()
    } else {
        format!("{value}{unit}")
    }
}

/// A named tag anchored to a grid point; it names the net at that point.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetLabel {
    pub id: u64,
    pub name: String,
    pub pos: GridPos,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Schematic {
    components: Vec<Component>,
    wires: Vec<Wire>,
    #[serde(default)]
    labels: Vec<NetLabel>,
    next_id: u64,
}

impl Schematic {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn components(&self) -> &[Component] {
        &self.components
    }

    /// Place a new component, auto-assigning the next free designator and
    /// the kind's default value.
    pub fn add_component(&mut self, kind: ComponentKind, pos: GridPos) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        let designator = self.next_designator(kind.prefix());
        self.components
            .push(Component::new(id, kind, designator, pos));
        id
    }

    pub fn remove_components(&mut self, ids: &HashSet<u64>) {
        self.components.retain(|c| !ids.contains(&c.id));
    }

    /// Add a wire segment. Returns `None` for zero-length, diagonal, or
    /// exactly duplicate spans.
    pub fn add_wire(&mut self, start: GridPos, end: GridPos) -> Option<u64> {
        if self.wires.iter().any(|w| w.same_span(start, end)) {
            return None;
        }
        let id = self.next_id;
        let wire = Wire::new(id, start, end)?;
        self.next_id += 1;
        self.wires.push(wire);
        Some(id)
    }

    pub fn wires(&self) -> &[Wire] {
        &self.wires
    }

    pub fn wire(&self, id: u64) -> Option<&Wire> {
        self.wires.iter().find(|w| w.id == id)
    }

    pub fn wire_mut(&mut self, id: u64) -> Option<&mut Wire> {
        self.wires.iter_mut().find(|w| w.id == id)
    }

    /// Set a wire's span, rejecting zero-length, diagonal and duplicate
    /// spans.
    pub fn set_wire_span(&mut self, id: u64, start: GridPos, end: GridPos) -> bool {
        if Wire::new(id, start, end).is_none() {
            return false;
        }
        if self
            .wires
            .iter()
            .any(|w| w.id != id && w.same_span(start, end))
        {
            return false;
        }
        match self.wire_mut(id) {
            Some(w) => {
                w.start = start;
                w.end = end;
                true
            }
            None => false,
        }
    }

    /// Move one endpoint. The other endpoint stays put, so the move must
    /// keep the wire axis-aligned.
    pub fn move_wire_endpoint(&mut self, id: u64, end: WireEnd, pos: GridPos) -> bool {
        let Some(wire) = self.wire(id).copied() else {
            return false;
        };
        let (start, end_pos) = match end {
            WireEnd::Start => (pos, wire.end),
            WireEnd::End => (wire.start, pos),
        };
        self.set_wire_span(id, start, end_pos)
    }

    /// Move both endpoints by `delta` (translation).
    pub fn translate_wire(&mut self, id: u64, delta: GridPos) -> bool {
        let Some(wire) = self.wire(id).copied() else {
            return false;
        };
        self.set_wire_span(
            id,
            (wire.start.0 + delta.0, wire.start.1 + delta.1),
            (wire.end.0 + delta.0, wire.end.1 + delta.1),
        )
    }

    pub fn remove_wires(&mut self, ids: &HashSet<u64>) {
        self.wires.retain(|w| !ids.contains(&w.id));
    }

    pub fn labels(&self) -> &[NetLabel] {
        &self.labels
    }

    pub fn label(&self, id: u64) -> Option<&NetLabel> {
        self.labels.iter().find(|l| l.id == id)
    }

    pub fn label_mut(&mut self, id: u64) -> Option<&mut NetLabel> {
        self.labels.iter_mut().find(|l| l.id == id)
    }

    /// Add a label at a grid point. Name validity is checked by
    /// [`labels::validate`] rather than here, so loaded projects can be
    /// inspected before they are fixed.
    pub fn add_label(&mut self, name: impl Into<String>, pos: GridPos) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        self.labels.push(NetLabel {
            id,
            name: name.into(),
            pos,
        });
        id
    }

    /// Move a label to another grid point; `false` if the id is unknown.
    pub fn move_label(&mut self, id: u64, pos: GridPos) -> bool {
        match self.label_mut(id) {
            Some(label) => {
                label.pos = pos;
                true
            }
            None => false,
        }
    }

    pub fn remove_labels(&mut self, ids: &HashSet<u64>) {
        self.labels.retain(|l| !ids.contains(&l.id));
    }

    /// Nearest wire within `tol` grid units of the point (topmost last).
    pub fn wire_at(&self, world: (f32, f32), tol: f32) -> Option<u64> {
        let mut best: Option<(u64, f32)> = None;
        for w in self.wires.iter().rev() {
            let d = w.distance_to(world);
            if d <= tol && best.is_none_or(|(_, bd)| d < bd) {
                best = Some((w.id, d));
            }
        }
        best.map(|(id, _)| id)
    }

    /// All wires whose bounding box intersects the world rect.
    pub fn wires_in_rect(&self, lo: (f32, f32), hi: (f32, f32)) -> Vec<u64> {
        self.wires
            .iter()
            .filter(|w| {
                let (wmin, wmax) = w.bounds();
                wmin.0 as f32 <= hi.0
                    && wmax.0 as f32 >= lo.0
                    && (wmin.1 as f32) <= hi.1
                    && (wmax.1 as f32) >= lo.1
            })
            .map(|w| w.id)
            .collect()
    }

    pub fn component(&self, id: u64) -> Option<&Component> {
        self.components.iter().find(|c| c.id == id)
    }

    pub fn component_mut(&mut self, id: u64) -> Option<&mut Component> {
        self.components.iter_mut().find(|c| c.id == id)
    }

    /// Topmost (most recently placed) component at a world point.
    pub fn component_at(&self, world: (f32, f32)) -> Option<u64> {
        self.components
            .iter()
            .rev()
            .find(|c| c.contains_world_point(world))
            .map(|c| c.id)
    }

    /// All components whose bounding box intersects the world rect.
    pub fn components_in_rect(&self, lo: (f32, f32), hi: (f32, f32)) -> Vec<u64> {
        self.components
            .iter()
            .filter(|c| {
                let (cmin, cmax) = c.bounds();
                cmin.0 as f32 <= hi.0
                    && cmax.0 as f32 >= lo.0
                    && (cmin.1 as f32) <= hi.1
                    && (cmax.1 as f32) >= lo.1
            })
            .map(|c| c.id)
            .collect()
    }

    /// Next free designator for a prefix: one more than the highest number
    /// currently in use (R1 and R3 on the sheet → R4).
    fn next_designator(&self, prefix: &str) -> String {
        let max_used = self
            .components
            .iter()
            .filter_map(|c| c.designator.strip_prefix(prefix))
            .filter_map(|suffix| suffix.parse::<u64>().ok())
            .max()
            .unwrap_or(0);
        format!("{prefix}{}", max_used + 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn designators_increment_per_prefix() {
        let mut s = Schematic::new();
        let r1 = s.add_component(ComponentKind::Resistor, (0, 0));
        let r2 = s.add_component(ComponentKind::Resistor, (10, 0));
        let v1 = s.add_component(ComponentKind::VoltageSource, (0, 10));
        assert_eq!(s.component(r1).unwrap().designator, "R1");
        assert_eq!(s.component(r2).unwrap().designator, "R2");
        assert_eq!(s.component(v1).unwrap().designator, "V1");
        assert_eq!(s.component(r1).unwrap().value, "1k");
    }

    #[test]
    fn designator_uses_max_plus_one_after_delete() {
        let mut s = Schematic::new();
        let r1 = s.add_component(ComponentKind::Resistor, (0, 0));
        s.add_component(ComponentKind::Resistor, (10, 0)); // R2
        s.remove_components(&HashSet::from([r1]));
        let r3 = s.add_component(ComponentKind::Resistor, (20, 0));
        // R2 still exists, so the next one is R3, not a reused R1.
        assert_eq!(s.component(r3).unwrap().designator, "R3");
        assert_eq!(s.components().len(), 2);
    }

    #[test]
    fn rotation_is_clockwise_and_period_four() {
        let mut r = Rotation::R0;
        let mut p = (1, 0);
        let original = p;
        for expected in [(0, 1), (-1, 0), (0, -1), (1, 0)] {
            r = r.cw();
            p = r.apply(original);
            assert_eq!(p, expected);
        }
        assert_eq!(r, Rotation::R0);
    }

    #[test]
    fn rotated_resistor_pins_and_bounds() {
        let mut s = Schematic::new();
        let id = s.add_component(ComponentKind::Resistor, (10, 10));
        let c = s.component_mut(id).unwrap();
        assert_eq!(c.pin_positions(), vec![(7, 10), (13, 10)]);
        assert_eq!(c.bounds(), ((7, 9), (13, 11)));
        c.rotation = Rotation::R90;
        assert_eq!(c.pin_positions(), vec![(10, 7), (10, 13)]);
        assert_eq!(c.bounds(), ((9, 7), (11, 13)));
    }

    #[test]
    fn wire_endpoint_move_keeps_axis_and_rejects_degenerate() {
        let mut s = Schematic::new();
        let id = s.add_wire((0, 0), (5, 0)).unwrap();
        assert!(s.move_wire_endpoint(id, WireEnd::End, (8, 0)));
        assert_eq!(s.wire(id).unwrap().end, (8, 0));
        assert!(!s.move_wire_endpoint(id, WireEnd::End, (8, 3)), "diagonal");
        assert!(
            !s.move_wire_endpoint(id, WireEnd::Start, (8, 0)),
            "zero length"
        );
        assert_eq!(s.wire(id).unwrap().start, (0, 0));

        let v = s.add_wire((10, 0), (10, 5)).unwrap();
        assert!(s.move_wire_endpoint(v, WireEnd::Start, (10, -2)));
        assert_eq!(s.wire(v).unwrap().start, (10, -2));

        assert!(!s.move_wire_endpoint(999, WireEnd::End, (0, 0)));
    }

    #[test]
    fn wire_translation_moves_both_ends_and_rejects_duplicates() {
        let mut s = Schematic::new();
        let a = s.add_wire((0, 0), (5, 0)).unwrap();
        let b = s.add_wire((10, 0), (15, 0)).unwrap();
        assert!(!s.translate_wire(b, (-10, 0)), "would duplicate wire a");
        assert_eq!(s.wire(b).unwrap().start, (10, 0));

        assert!(s.translate_wire(a, (2, 3)));
        assert_eq!(
            (s.wire(a).unwrap().start, s.wire(a).unwrap().end),
            ((2, 3), (7, 3))
        );
    }

    #[test]
    fn ground_pin_is_at_its_origin() {
        let mut s = Schematic::new();
        let id = s.add_component(ComponentKind::Ground, (5, 5));
        let c = s.component(id).unwrap();
        assert_eq!(c.pin_positions(), vec![(5, 5)]);
        assert!(!c.kind.has_value());
    }

    #[test]
    fn hit_test_and_marquee() {
        let mut s = Schematic::new();
        let r = s.add_component(ComponentKind::Resistor, (0, 0)); // bbox -3..3, -1..1
        let v = s.add_component(ComponentKind::VoltageSource, (20, 20));
        assert_eq!(s.component_at((0.5, 0.5)), Some(r));
        // Topmost wins: V placed later, but it isn't at this point.
        assert_eq!(s.component_at((20.0, 21.0)), Some(v));
        assert_eq!(s.component_at((100.0, 100.0)), None);

        let all = s.components_in_rect((-5.0, -5.0), (30.0, 30.0));
        assert_eq!(all.len(), 2);
        let only_r = s.components_in_rect((-5.0, -5.0), (5.0, 5.0));
        assert_eq!(only_r, vec![r]);
    }
}

#[cfg(test)]
mod caption_tests {
    use super::*;

    #[test]
    fn captions_describe_what_is_simulated() {
        let mut v = Component::new(0, ComponentKind::VoltageSource, "V1", (0, 0));
        v.value = "12".into();
        assert_eq!(v.caption(), "12");

        let mut sin = SinParams {
            amplitude: "5m".into(),
            ..Default::default()
        };
        v.waveform = Some(Waveform::Sin(sin.clone()));
        assert_eq!(v.caption(), "5mV 1kHz sine");
        sin.offset = "2.5".into();
        sin.freq = "50Hz".into();
        v.waveform = Some(Waveform::Sin(sin));
        assert_eq!(v.caption(), "2.5V + 5mV 50Hz sine");

        v.waveform = Some(Waveform::Pulse(PulseParams {
            pulsed: "5".into(),
            ..Default::default()
        }));
        assert_eq!(v.caption(), "0 to 5V pulse");
        v.kind = ComponentKind::CurrentSource;
        assert_eq!(v.caption(), "0 to 5A pulse");

        let q = Component::new(1, ComponentKind::Npn, "Q1", (0, 0));
        assert_eq!(q.caption(), "2N3904");
        let r = Component::new(2, ComponentKind::Resistor, "R1", (0, 0));
        assert_eq!(r.caption(), "1k");
        let mut u = Component::new(3, ComponentKind::OpAmp, "U1", (0, 0));
        assert_eq!(u.caption(), "gain 100k");
        (u.output_min, u.output_max) = ("-12".into(), "12".into());
        assert_eq!(u.caption(), "-12 to 12V");
    }
}

#[cfg(test)]
mod nonlinear_tests {
    use super::*;

    #[test]
    fn nonlinear_pins_and_names() {
        assert_eq!(ComponentKind::Diode.pins(), &[(-3, 0), (3, 0)]);
        assert_eq!(ComponentKind::Diode.pin_names(), &["A", "K"]);
        assert_eq!(ComponentKind::Npn.pins(), &[(0, -3), (-3, 0), (0, 3)]);
        assert_eq!(ComponentKind::Npn.pin_names(), &["C", "B", "E"]);
        assert_eq!(ComponentKind::Pnp.pin_names(), &["C", "B", "E"]);
        assert_eq!(ComponentKind::Nmos.pin_names(), &["D", "G", "S"]);
        assert_eq!(ComponentKind::Pmos.pins(), &[(0, -3), (-3, 0), (0, 3)]);
        assert!(ComponentKind::Diode.is_nonlinear());
        assert!(!ComponentKind::Resistor.is_nonlinear());
        assert!(!ComponentKind::Npn.has_value());
        assert!(ComponentKind::Npn.default_value().is_empty());
    }

    #[test]
    fn nonlinear_designators_share_prefixes() {
        let mut s = Schematic::new();
        let d = s.add_component(ComponentKind::Diode, (0, 0));
        let q1 = s.add_component(ComponentKind::Npn, (10, 0));
        let q2 = s.add_component(ComponentKind::Pnp, (20, 0));
        let m1 = s.add_component(ComponentKind::Nmos, (30, 0));
        let m2 = s.add_component(ComponentKind::Pmos, (40, 0));
        assert_eq!(s.component(d).unwrap().designator, "D1");
        assert_eq!(s.component(q1).unwrap().designator, "Q1");
        assert_eq!(s.component(q2).unwrap().designator, "Q2");
        assert_eq!(s.component(m1).unwrap().designator, "M1");
        assert_eq!(s.component(m2).unwrap().designator, "M2");
    }

    #[test]
    fn nonlinear_pins_rotate_with_the_component() {
        let mut s = Schematic::new();
        let id = s.add_component(ComponentKind::Npn, (10, 10));
        let c = s.component_mut(id).unwrap();
        c.rotation = Rotation::R90;
        assert_eq!(c.pin_positions(), vec![(13, 10), (10, 7), (7, 10)]);
    }

    #[test]
    fn flipping_mirrors_on_screen_in_any_rotation() {
        for kind in ComponentKind::ALL {
            let mut c = Component::new(0, kind, "X1", (10, 10));
            for step in 0..8 {
                if step == 4 {
                    c.flip();
                }
                c.rotation = c.rotation.cw();
                let mut flipped = c.clone();
                flipped.flip();
                let mirror = |(x, y): GridPos| (x, 20 - y);
                let expected: Vec<GridPos> = c.pin_positions().into_iter().map(mirror).collect();
                assert_eq!(flipped.pin_positions(), expected, "{kind:?}");
                let (min, max) = c.bounds();
                assert_eq!(
                    flipped.bounds(),
                    ((min.0, 20 - max.1), (max.0, 20 - min.1)),
                    "{kind:?}"
                );
                flipped.flip();
                assert_eq!(flipped, c);
            }
        }
    }

    #[test]
    fn a_model_adds_supply_pins_to_an_op_amp() {
        let mut u = Component::new(0, ComponentKind::OpAmp, "U1", (10, 10));
        assert_eq!((u.pin_positions().len(), u.bounds().0), (3, (7, 8)));
        u.model = "LM358".into();
        assert_eq!(u.pin_positions()[3..], [(10, 7), (10, 13)]);
        assert_eq!(u.bounds(), ((7, 7), (13, 13)));
        assert_eq!(u.caption(), "LM358");
    }

    #[test]
    fn supply_pins_stay_put_when_an_op_amp_is_turned_or_flipped() {
        let mut u = Component::new(0, ComponentKind::OpAmp, "U1", (0, 0));
        u.model = "LM358".into();
        for _ in 0..4 {
            let before = u.pin_positions();
            let expected = if before[2].1 == 0 {
                [(0, -3), (0, 3)]
            } else {
                [(3, 0), (-3, 0)]
            };
            assert_eq!(before[3..], expected);
            u.flip();
            let mirrored: Vec<GridPos> = before[..3].iter().map(|&(x, y)| (x, -y)).collect();
            assert_eq!(u.pin_positions()[..3], mirrored);
            assert_eq!(u.pin_positions()[3..], expected);
            u.flip();
            u.rotation = u.rotation.cw();
        }
    }

    #[test]
    fn mirrored_is_saved_only_when_set() {
        let mut c = Component::new(0, ComponentKind::OpAmp, "U1", (0, 0));
        assert!(!serde_json::to_string(&c).unwrap().contains("mirrored"));
        c.flip();
        // The non-inverting input is now on top.
        assert_eq!(c.pin_positions(), [(-3, 1), (-3, -1), (3, 0)]);
        let json = serde_json::to_string(&c).unwrap();
        assert_eq!(serde_json::from_str::<Component>(&json).unwrap(), c);
    }

    #[test]
    fn v2_component_json_gets_instance_defaults() {
        let json = r#"{
            "id": 3,
            "kind": "Resistor",
            "designator": "R1",
            "value": "1k",
            "pos": [0, 0],
            "rotation": "R0"
        }"#;
        let c: Component = serde_json::from_str(json).unwrap();
        assert_eq!(c.model, "");
        assert_eq!(c.area, "1");
        assert_eq!(c.width, "100u");
        assert_eq!(c.length, "100u");
        assert_eq!(c.multiplier, "1");
        assert_eq!(c.ac_amplitude, "1");
        assert!(c.waveform.is_none());
    }
}
