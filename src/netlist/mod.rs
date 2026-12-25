//! Schematic → SPICE netlist generation and pre-run validation.
//!
//! Net names are derived from connectivity: the net containing a ground
//! symbol becomes `0`, labelled nets use the label name, and the rest get
//! `net0`, `net1`, … in a geometry-stable order. Ground symbols emit no
//! netlist line; their pins only define node `0`.

use std::collections::HashMap;

pub mod directives;

use crate::analysis::Analyses;
use crate::models::{DeviceModel, ModelStore, OpAmpPin};
use crate::schematic::labels;
use crate::schematic::nets::{compute_nets, net_names};
use crate::schematic::{Component, ComponentKind, Schematic};

/// Problems found while generating the netlist.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Validation {
    /// Fatal problems: the netlist will not simulate as written.
    pub errors: Vec<String>,
    /// Non-fatal problems: the netlist simulates, but probably not as drawn.
    pub warnings: Vec<String>,
}

impl Validation {
    pub fn has_errors(&self) -> bool {
        !self.errors.is_empty()
    }

    pub fn is_clean(&self) -> bool {
        self.errors.is_empty() && self.warnings.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Netlist {
    /// SPICE deck text, ending in `.end`.
    pub text: String,
    pub validation: Validation,
}

impl Netlist {
    /// Deck for an actual ngspice batch run: the circuit, one `analysis`
    /// line (see [`crate::analysis::AnalysisKind::spice_line`]), and the
    /// `.control` block that writes an ASCII `output.raw` into the process
    /// working directory.
    pub fn run_deck(&self, analysis: &str) -> String {
        let circuit = self
            .text
            .strip_suffix(".end\n")
            .or_else(|| self.text.strip_suffix(".end"))
            .unwrap_or(&self.text)
            .trim_end();
        format!(
            "{circuit}\n\
             {analysis}\n\
             .control\n  set filetype=ascii\n  run\n  write output.raw\n.endc\n.end\n"
        )
    }

    /// Circuit text plus every enabled analysis line, for the preview pane.
    pub fn with_analyses(mut self, analyses: &Analyses) -> Netlist {
        let lines: Vec<String> = analyses
            .enabled()
            .into_iter()
            .map(|kind| kind.spice_line(analyses))
            .collect();
        if lines.is_empty() {
            return self;
        }
        let body = self
            .text
            .strip_suffix(".end\n")
            .or_else(|| self.text.strip_suffix(".end"))
            .unwrap_or(&self.text)
            .trim_end();
        self.text = format!("{body}\n{}\n.end\n", lines.join("\n"));
        self
    }
}

/// Compile the schematic to SPICE netlist text and collect validation
/// messages. The text is best-effort even when `validation` reports errors,
/// so the preview panel always has something to show.
///
/// Devices can use the bundled models only; see [`generate_with`].
pub fn generate(s: &Schematic) -> Netlist {
    generate_with(s, &ModelStore::default(), "")
}

/// Like [`generate`], with the project's own models and extra SPICE
/// `directives`, which follow the model cards. Directives that don't pass
/// [`directives::check`] are reported and left out.
pub fn generate_with(s: &Schematic, models: &ModelStore, directives: &str) -> Netlist {
    let map = compute_nets(s);
    let names = net_names(s, &map);

    let mut pin_net: HashMap<(u64, usize), &str> = HashMap::new();
    for (i, net) in map.nets.iter().enumerate() {
        for &(cid, pidx) in &net.pins {
            pin_net.insert((cid, pidx), names[i].as_str());
        }
    }

    let mut validation = Validation::default();
    if !s
        .components()
        .iter()
        .any(|c| c.kind == ComponentKind::Ground)
    {
        validation
            .errors
            .push("no ground: place a GND symbol so node 0 is defined".to_string());
    }
    let label_validation = labels::validate(s, &map);
    validation.errors.extend(label_validation.errors);
    validation.warnings.extend(label_validation.warnings);

    let mut lines = vec!["* rspice netlist".to_string()];
    // Referenced models in order of first use, each emitted once.
    let mut used_models: Vec<&DeviceModel> = Vec::new();
    for c in s.components() {
        if c.kind == ComponentKind::Ground {
            continue;
        }
        check_designator(c, &mut validation);
        let nodes: Vec<&str> = (0..c.pin_positions().len())
            .map(|i| pin_net.get(&(c.id, i)).copied().unwrap_or("?"))
            .collect();
        if c.kind.is_nonlinear() {
            let model = resolve_model(c, models, &mut validation);
            if let Some(model) = model
                && !used_models.contains(&model)
            {
                used_models.push(model);
            }
            let vdmos = model.is_some_and(|m| m.vdmos);
            lines.push(device_line(c, &nodes, vdmos, &mut validation));
            continue;
        }
        if c.has_supply_pins() {
            if let Some(model) = resolve_model(c, models, &mut validation) {
                if !used_models.contains(&model) {
                    used_models.push(model);
                }
                let order: Vec<&str> = model
                    .op_amp_pins
                    .iter()
                    .map(|(_, pin)| nodes[pin.component_pin()])
                    .collect();
                lines.push(format!(
                    "X{} {} {}",
                    c.designator,
                    order.join(" "),
                    model.name
                ));
            }
            continue;
        }
        if c.kind == ComponentKind::OpAmp {
            lines.push(op_amp_line(c, &nodes, &mut validation));
            continue;
        }
        let base_value = c.spice_value();
        let base_value = base_value.trim();
        if c.waveform.is_none() || !c.kind.is_source() {
            if base_value.is_empty() {
                validation
                    .errors
                    .push(format!("{}: missing value", c.designator));
            } else if !value_is_valid(c.kind, base_value) {
                validation
                    .errors
                    .push(format!("{}: invalid value '{base_value}'", c.designator));
            }
        }
        let mut value = base_value.to_string();
        if c.kind.is_source() && !c.ac_amplitude.trim().is_empty() {
            let ac = c.ac_amplitude.trim();
            if parse_value(ac).is_none() {
                validation
                    .errors
                    .push(format!("{}: invalid AC amplitude '{ac}'", c.designator));
            }
            value = format!("{base_value} AC {ac}");
        }
        lines.push(format!("{} {} {value}", c.designator, nodes.join(" ")));
    }
    // Text fields can't hold line breaks, but a project file could: each
    // would start a new line in the deck, with any command on it.
    for line in &mut lines {
        if line.contains(['\n', '\r']) {
            *line = line.replace(['\n', '\r'], " ");
            validation
                .errors
                .push(format!("line breaks are not allowed in: {line}"));
        }
    }
    lines.extend(used_models.iter().map(|m| m.card.clone()));
    let directive_errors = directives::check(directives);
    if directive_errors.is_empty() {
        let text = directives.trim_end();
        if !text.is_empty() {
            lines.push(text.to_string());
        }
    }
    validation.errors.extend(directive_errors);
    lines.push(".end".to_string());

    for &(cid, pidx, _) in &map.unconnected_pins {
        let Some(c) = s.component(cid) else { continue };
        let pin = OpAmpPin::USUAL_ORDER
            .into_iter()
            .find(|pin| c.kind == ComponentKind::OpAmp && pin.component_pin() == pidx)
            .map_or_else(|| (pidx + 1).to_string(), |pin| pin.label().to_string());
        validation
            .warnings
            .push(format!("{}: pin {pin} is unconnected", c.designator));
    }

    Netlist {
        text: lines.join("\n") + "\n",
        validation,
    }
}

/// A designator starts a deck line, so anything but a plain name could turn
/// the line into another element or into a command such as `.include`.
fn check_designator(c: &Component, validation: &mut Validation) {
    let name = &c.designator;
    let prefix = c.kind.prefix();
    let has_prefix = name
        .get(..prefix.len())
        .is_some_and(|start| start.eq_ignore_ascii_case(prefix));
    if !has_prefix || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        validation.errors.push(format!(
            "invalid designator '{name}': use letters, digits and underscores, \
             starting with {prefix}"
        ));
    }
}

/// Netlist line of a diode, BJT or MOSFET, reporting bad instance
/// parameters. `nodes` are in [`ComponentKind::pin_names`] order.
fn device_line(c: &Component, nodes: &[&str], vdmos: bool, validation: &mut Validation) -> String {
    let mut nodes = nodes.to_vec();
    let params = match c.kind {
        // ngspice rejects W and L on these, and they have no bulk node.
        ComponentKind::Nmos | ComponentKind::Pmos if vdmos => {
            vec![("M", "multiplier", &c.multiplier)]
        }
        ComponentKind::Nmos | ComponentKind::Pmos => {
            // Discrete parts have three pins: the bulk is tied to the source.
            nodes.push(nodes[2]);
            vec![
                ("W", "width", &c.width),
                ("L", "length", &c.length),
                ("M", "multiplier", &c.multiplier),
            ]
        }
        // Always named: ngspice rejects a positional area on diodes.
        _ => vec![("area", "area", &c.area)],
    };
    let mut line = format!("{} {} {}", c.designator, nodes.join(" "), c.model.trim());
    for (key, label, value) in params {
        let value = value.trim();
        if parse_value(value).is_none_or(|v| v <= 0.0) {
            validation.errors.push(format!(
                "{}: invalid {label} '{value}': use a positive number",
                c.designator
            ));
        }
        line.push_str(&format!(" {key}={value}"));
    }
    line
}

/// An ideal op-amp is a voltage-controlled voltage source from its inputs to
/// ground. With output limits it follows a tanh curve, which has the full
/// gain mid-range and flattens towards the limits without corners that would
/// upset the solver.
fn op_amp_line(c: &Component, nodes: &[&str], validation: &mut Validation) -> String {
    let (inverting, non_inverting, output) = (nodes[0], nodes[1], nodes[2]);
    let gain = c.value.trim();
    let gain_value = parse_value(gain).filter(|g| *g > 0.0);
    if gain_value.is_none() {
        validation.errors.push(format!(
            "{}: invalid gain '{gain}': use a positive number",
            c.designator
        ));
    }

    let (min, max) = (c.output_min.trim(), c.output_max.trim());
    if !(min.is_empty() && max.is_empty()) {
        match (parse_value(min), parse_value(max)) {
            (Some(min), Some(max)) if min < max => {
                let (middle, half) = ((min + max) / 2.0, (max - min) / 2.0);
                let gain = gain_value.unwrap_or(1.0);
                return format!(
                    "B{} {output} 0 V={middle}+{half}*tanh({gain}*V({non_inverting},{inverting})/{half})",
                    c.designator
                );
            }
            _ => validation.errors.push(format!(
                "{}: invalid output limits '{min}' to '{max}': use two voltages, lowest \
                 first, or leave both empty",
                c.designator
            )),
        }
    }
    format!(
        "E{} {output} 0 {non_inverting} {inverting} {gain}",
        c.designator
    )
}

/// Find the model a device refers to, reporting a missing, unknown or
/// incompatible one.
fn resolve_model<'a>(
    c: &Component,
    models: &'a ModelStore,
    validation: &mut Validation,
) -> Option<&'a DeviceModel> {
    let name = c.model.trim();
    let error = if name.is_empty() {
        format!("{}: no model selected", c.designator)
    } else {
        match models.get(name) {
            Some(model) if model.kind.accepts(c.kind) => return Some(model),
            Some(model) => format!(
                "{}: model '{name}' is for a different device type ({})",
                c.designator,
                model.kind.label()
            ),
            None => format!("{}: unknown model '{name}'", c.designator),
        }
    };
    validation.errors.push(error);
    None
}

/// Parse a SPICE numeric value with an optional engineering suffix
/// (`k`, `meg`, `m`, `u`/`µ`, `n`, `p`, `f`, `g`, `t`). Trailing unit
/// letters are ignored, matching SPICE's own value parser.
pub fn parse_value(raw: &str) -> Option<f64> {
    let s = raw.trim().replace(['µ', 'μ'], "u");
    if s.is_empty() || s.contains(['\n', '\r']) {
        return None;
    }
    let lower = s.to_ascii_lowercase();
    const SUFFIXES: [(&str, f64); 9] = [
        ("meg", 1e6),
        ("t", 1e12),
        ("g", 1e9),
        ("k", 1e3),
        ("m", 1e-3),
        ("u", 1e-6),
        ("n", 1e-9),
        ("p", 1e-12),
        ("f", 1e-15),
    ];
    for (suffix, multiplier) in SUFFIXES {
        if let Some(pos) = lower.find(suffix) {
            let number = &s[..pos];
            if let Ok(v) = number.parse::<f64>() {
                return Some(v * multiplier);
            }
        }
    }
    s.parse::<f64>().ok()
}

/// A value is valid if it parses as a number, or — for sources — if it is a
/// SPICE function form such as `DC 1`, `SIN(0 1 1k)` or `PULSE(...)`.
fn value_is_valid(kind: ComponentKind, value: &str) -> bool {
    if parse_value(value).is_some() {
        return true;
    }
    if matches!(
        kind,
        ComponentKind::VoltageSource | ComponentKind::CurrentSource
    ) {
        let v = value.to_ascii_lowercase();
        return ["dc ", "ac ", "sin", "pulse", "pwl", "exp", "sffm"]
            .iter()
            .any(|prefix| v.starts_with(prefix));
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models;
    use crate::schematic::{GridPos, PulseParams, Rotation, SinParams, Waveform};

    fn wire(s: &mut Schematic, a: GridPos, b: GridPos) {
        assert!(s.add_wire(a, b).is_some(), "wire {a:?}-{b:?} rejected");
    }

    /// V1 — R1 — C1 low-pass with C1 to ground: nets `net0` (in),
    /// `net1` (out), `0`.
    fn rc_lowpass() -> Schematic {
        let mut s = Schematic::new();
        s.add_component(ComponentKind::VoltageSource, (0, 0)); // (0,-3) (0,3)
        s.add_component(ComponentKind::Resistor, (10, -8)); // (7,-8) (13,-8)
        let c = s.add_component(ComponentKind::Capacitor, (10, 8)); // rot R90
        s.component_mut(c).unwrap().rotation = Rotation::R90; // (10,5) (10,11)
        s.add_component(ComponentKind::Ground, (0, 8)); // (0,8)

        wire(&mut s, (0, -3), (0, -8));
        wire(&mut s, (0, -8), (7, -8));
        wire(&mut s, (13, -8), (13, 5));
        wire(&mut s, (13, 5), (10, 5));
        wire(&mut s, (0, 3), (0, 8));
        wire(&mut s, (10, 11), (10, 12));
        wire(&mut s, (10, 12), (0, 12));
        wire(&mut s, (0, 12), (0, 8));
        s
    }

    #[test]
    fn rc_lowpass_compiles_to_expected_netlist() {
        let netlist = generate(&rc_lowpass());
        assert_eq!(
            netlist.text,
            "* rspice netlist\n\
             V1 net0 0 1 AC 1\n\
             R1 net0 net1 1k\n\
             C1 net1 0 1u\n\
             .end\n"
        );
        assert_eq!(netlist.validation, Validation::default());
    }

    /// The RC filter with named `in` / `out` nets.
    fn rc_lowpass_labelled() -> Schematic {
        let mut s = rc_lowpass();
        s.add_label("in", (3, -8));
        s.add_label("out", (13, -3));
        s
    }

    #[test]
    fn labelled_rc_compiles_to_expected_netlist() {
        let netlist = generate(&rc_lowpass_labelled());
        assert_eq!(
            netlist.text,
            "* rspice netlist\n\
             V1 in 0 1 AC 1\n\
             R1 in out 1k\n\
             C1 out 0 1u\n\
             .end\n"
        );
        assert_eq!(netlist.validation, Validation::default());
    }

    #[test]
    fn label_rules_flow_into_netlist_validation() {
        let mut s = rc_lowpass_labelled();
        s.add_label("alternate", (13, 4)); // same net as `out`
        let v = generate(&s).validation;
        assert!(
            v.errors.iter().any(|e| e.contains("conflicting labels")),
            "{v:?}"
        );

        let mut s = rc_lowpass();
        s.add_label("floating", (50, 50));
        let v = generate(&s).validation;
        assert!(
            v.warnings.iter().any(|w| w.contains("not attached")),
            "{v:?}"
        );

        let mut s = rc_lowpass();
        s.add_label("gnd", (0, 6)); // on the ground return wire
        let v = generate(&s).validation;
        assert!(v.errors.iter().any(|e| e.contains("ground net")), "{v:?}");
    }

    #[test]
    fn auto_net_names_do_not_depend_on_wire_order() {
        let a = generate(&rc_lowpass());

        let mut s = rc_lowpass();
        let mut reversed: Vec<(GridPos, GridPos)> =
            s.wires().iter().map(|w| (w.start, w.end)).collect();
        reversed.reverse();
        let ids: Vec<u64> = s.wires().iter().map(|w| w.id).collect();
        s.remove_wires(&ids.into_iter().collect());
        for (start, end) in reversed {
            wire(&mut s, start, end);
        }

        assert_eq!(generate(&s).text, a.text);
    }

    #[test]
    fn missing_ground_is_an_error() {
        let mut s = Schematic::new();
        let r = s.add_component(ComponentKind::Resistor, (0, 0));
        let d = s.add_component(ComponentKind::Resistor, (10, 0));
        wire(&mut s, (3, 0), (7, 0));
        assert!(generate(&s).validation.has_errors());
        let v = generate(&s).validation;
        assert!(v.errors.iter().any(|e| e.contains("no ground")), "{v:?}");
        assert_eq!(s.component(r).unwrap().designator, "R1");
        assert_eq!(s.component(d).unwrap().designator, "R2");
    }

    #[test]
    fn empty_and_invalid_values_are_errors() {
        let mut s = Schematic::new();
        s.add_component(ComponentKind::Ground, (0, 0));
        let r = s.add_component(ComponentKind::Resistor, (5, 0));
        s.component_mut(r).unwrap().value = String::new();
        let v = generate(&s).validation;
        assert!(
            v.errors.iter().any(|e| e.contains("R1: missing value")),
            "{v:?}"
        );

        s.component_mut(r).unwrap().value = "1x2".to_string();
        let v = generate(&s).validation;
        assert!(
            v.errors.iter().any(|e| e.contains("R1: invalid value")),
            "{v:?}"
        );
    }

    #[test]
    fn source_waveform_values_are_valid() {
        let mut s = Schematic::new();
        s.add_component(ComponentKind::Ground, (0, 0));
        let v = s.add_component(ComponentKind::VoltageSource, (5, 0));
        for text in ["DC 1", "SIN(0 1 1k)", "PULSE(0 5 1u 1u 1u 1m 2m)"] {
            s.component_mut(v).unwrap().value = text.to_string();
            let validation = generate(&s).validation;
            assert!(
                !validation.errors.iter().any(|e| e.contains("V1")),
                "{text}: {validation:?}"
            );
        }
    }

    #[test]
    fn unconnected_pins_are_warnings() {
        let mut s = Schematic::new();
        // Ground sits on the resistor's right pin, so only the left pin
        // (pin 1) is dangling.
        s.add_component(ComponentKind::Ground, (3, 0));
        s.add_component(ComponentKind::Resistor, (0, 0));
        let v = generate(&s).validation;
        assert!(!v.has_errors(), "{v:?}");
        assert_eq!(v.warnings.len(), 1, "{v:?}");
        assert!(v.warnings[0].starts_with("R1: pin 1"), "{v:?}");
    }

    #[test]
    fn parses_engineering_suffixes() {
        let cases = [
            ("1k", 1e3),
            ("2.2k", 2.2e3),
            ("1meg", 1e6),
            ("1MEG", 1e6),
            ("1m", 1e-3),
            ("0.5m", 5e-4),
            ("10u", 1e-5),
            ("10µ", 1e-5),
            ("10μ", 1e-5),
            ("4.7n", 4.7e-9),
            ("22p", 22e-12),
            ("3f", 3e-15),
            ("1g", 1e9),
            ("1t", 1e12),
            ("1e3", 1e3),
            ("-2.5", -2.5),
            ("1kohm", 1e3),
        ];
        for (text, expected) in &cases {
            let got = parse_value(text).unwrap_or_else(|| panic!("{text} did not parse"));
            assert!(
                (got - expected).abs() <= expected.abs() * 1e-12,
                "{text} → {got}"
            );
        }
        assert_eq!(parse_value("1k\n.control"), None);
        assert_eq!(parse_value("1x"), None);
        assert_eq!(parse_value(""), None);
        assert_eq!(parse_value("  "), None);
        assert_eq!(parse_value("abc"), None);
    }

    #[test]
    fn ground_net_is_named_zero() {
        let s = rc_lowpass();
        let netlist = generate(&s);
        assert!(netlist.text.contains("C1 net1 0 "), "{}", netlist.text);
        assert!(netlist.text.contains("V1 net0 0 "), "{}", netlist.text);
    }

    #[test]
    fn run_deck_inserts_analysis_and_control_block() {
        let deck = generate(&rc_lowpass()).run_deck(".tran 1u 10m uic");
        assert_eq!(
            deck,
            "* rspice netlist\n\
             V1 net0 0 1 AC 1\n\
             R1 net0 net1 1k\n\
             C1 net1 0 1u\n\
             .tran 1u 10m uic\n\
             .control\n\
             \x20 set filetype=ascii\n\
             \x20 run\n\
             \x20 write output.raw\n\
             .endc\n\
             .end\n"
        );
        assert_eq!(deck.lines().filter(|l| *l == ".end").count(), 1);
    }

    #[test]
    fn with_analyses_inserts_enabled_lines_before_end() {
        let analyses = Analyses {
            op: true,
            ac: crate::analysis::AcAnalysis {
                enabled: true,
                ..Default::default()
            },
            ..Default::default()
        };
        let netlist = generate(&rc_lowpass()).with_analyses(&analyses);
        assert_eq!(
            netlist.text,
            "* rspice netlist\n\
             V1 net0 0 1 AC 1\n\
             R1 net0 net1 1k\n\
             C1 net1 0 1u\n\
             .op\n\
             .ac dec 10 1 1meg\n\
             .tran 1u 10m uic\n\
             .end\n"
        );
    }

    #[test]
    fn source_waveforms_compile_to_spice_syntax() {
        let mut s = rc_lowpass();
        let v1 = s.components()[0].id;
        let c1 = s.components()[2].id;
        s.component_mut(v1).unwrap().waveform = Some(Waveform::Sin(SinParams {
            offset: "0".into(),
            amplitude: "2".into(),
            freq: "1k".into(),
            delay: "0".into(),
            theta: "0".into(),
        }));
        let text = generate(&s).text;
        assert!(text.contains("V1 net0 0 SIN(0 2 1k 0 0) AC 1\n"), "{text}");
        assert!(text.contains("C1 net1 0 1u\n"), "{text}");

        s.component_mut(v1).unwrap().waveform = Some(Waveform::Pulse(PulseParams {
            initial: "0".into(),
            pulsed: "5".into(),
            delay: "1u".into(),
            rise: "1u".into(),
            fall: "1u".into(),
            width: "1m".into(),
            period: "2m".into(),
        }));
        let text = generate(&s).text;
        assert!(
            text.contains("V1 net0 0 PULSE(0 5 1u 1u 1u 1m 2m) AC 1\n"),
            "{text}"
        );
        assert_eq!(s.component(c1).unwrap().value, "1u");
    }

    /// V1 — D1 — D2 to ground, both diodes using the default model.
    fn diode_chain() -> (Schematic, u64, u64) {
        let mut s = Schematic::new();
        s.add_component(ComponentKind::VoltageSource, (0, 0)); // (0,-3) (0,3)
        let d1 = s.add_component(ComponentKind::Diode, (3, -3)); // (0,-3) (6,-3)
        let d2 = s.add_component(ComponentKind::Diode, (9, -3)); // (6,-3) (12,-3)
        s.add_component(ComponentKind::Ground, (0, 3));
        s.add_component(ComponentKind::Ground, (12, -3));
        (s, d1, d2)
    }

    #[test]
    fn diodes_emit_model_cards_once_before_the_analysis() {
        let (mut s, _, d2) = diode_chain();
        s.component_mut(d2).unwrap().area = "2".into();
        s.component_mut(d2).unwrap().model = "1n4148".into();
        let netlist = generate(&s);
        assert_eq!(netlist.validation, Validation::default());
        let card = &models::builtin("1N4148").unwrap().card;
        let circuit = format!(
            "* rspice netlist\n\
             V1 net0 0 1 AC 1\n\
             D1 net0 net1 1N4148 area=1\n\
             D2 net1 0 1n4148 area=2\n\
             {card}\n"
        );
        assert_eq!(netlist.text, format!("{circuit}.end\n"));
        assert!(
            netlist
                .run_deck(".op")
                .starts_with(&format!("{circuit}.op\n"))
        );
    }

    #[test]
    fn transistors_emit_pins_in_spice_order() {
        let mut s = Schematic::new();
        for (i, kind) in [
            ComponentKind::Npn,
            ComponentKind::Pnp,
            ComponentKind::Nmos,
            ComponentKind::Pmos,
        ]
        .into_iter()
        .enumerate()
        {
            // Pins at the top (C/D), left (B/G) and bottom (E/S).
            let x = i as i32 * 10;
            s.add_component(kind, (x, 0));
            s.add_label(format!("top{i}"), (x, -3));
            s.add_label(format!("left{i}"), (x - 3, 0));
            s.add_component(ComponentKind::Ground, (x, 3));
        }
        let m1 = s.components()[4].id;
        let m = s.component_mut(m1).unwrap();
        (m.width, m.length, m.multiplier) = ("200u".into(), "50u".into(), "2".into());

        let netlist = generate(&s);
        assert!(!netlist.validation.has_errors(), "{:?}", netlist.validation);
        let card = |name| &models::builtin(name).unwrap().card;
        assert_eq!(
            netlist.text,
            format!(
                "* rspice netlist\n\
                 Q1 top0 left0 0 2N3904 area=1\n\
                 Q2 top1 left1 0 2N3906 area=1\n\
                 M1 top2 left2 0 0 2N7000 W=200u L=50u M=2\n\
                 M2 top3 left3 0 0 IRF9540 W=100u L=100u M=1\n\
                 {}\n{}\n{}\n{}\n.end\n",
                card("2N3904"),
                card("2N3906"),
                card("2N7000"),
                card("IRF9540"),
            )
        );
    }

    #[test]
    fn custom_models_are_emitted_verbatim_when_used() {
        let (mut s, d1, _) = diode_chain();
        s.component_mut(d1).unwrap().model = "red".into();
        assert_eq!(generate(&s).validation.errors, ["D1: unknown model 'red'"]);

        let card = ".model Red D(IS=1e-20 ; guess\n+ N=1.8)";
        let mut store = ModelStore::default();
        store.save(None, card).unwrap();
        store.save(None, ".model Unused D(IS=1n)").unwrap();
        let netlist = generate_with(&s, &store, "");
        assert!(!netlist.validation.has_errors(), "{:?}", netlist.validation);
        assert!(netlist.text.contains(card), "{}", netlist.text);
        assert!(!netlist.text.contains("Unused"), "{}", netlist.text);
    }

    #[test]
    fn directives_go_between_models_and_analyses() {
        let (s, ..) = diode_chain();
        let directives = "* helps convergence\n\n.options reltol=1e-4\n+ abstol=1p\n";
        let netlist = generate_with(&s, &ModelStore::default(), directives);
        assert_eq!(netlist.validation, Validation::default());
        let analyses = Analyses {
            op: true,
            ..Default::default()
        };
        let card = &models::builtin("1N4148").unwrap().card;
        let tail = format!("{card}\n{}\n", directives.trim_end());
        assert!(
            netlist.run_deck(".op").contains(&format!("{tail}.op\n")),
            "{}",
            netlist.text
        );
        let preview = netlist.with_analyses(&analyses).text;
        assert!(
            preview.ends_with(&format!("{tail}.op\n.tran 1u 10m uic\n.end\n")),
            "{preview}"
        );
    }

    #[test]
    fn refused_directives_are_errors_and_left_out() {
        let (s, ..) = diode_chain();
        let netlist = generate_with(
            &s,
            &ModelStore::default(),
            ".temp 50\n.control\nshell ls\n.endc",
        );
        assert!(netlist.validation.has_errors());
        assert_eq!(netlist.text, generate(&s).text);
    }

    #[test]
    fn line_breaks_cannot_add_deck_lines() {
        let inject = "1\n.control\nshell ls\n.endc".to_string();
        type Edit = fn(&mut Component, String);
        let edits: [Edit; 5] = [
            |c, x| c.value = x,
            |c, x| c.value = format!("DC {x}"),
            |c, x| c.ac_amplitude = x,
            |c, x| c.designator = x,
            |c, x| {
                c.waveform = Some(Waveform::Sin(SinParams {
                    freq: x,
                    ..Default::default()
                }))
            },
        ];
        for (i, edit) in edits.into_iter().enumerate() {
            let mut s = rc_lowpass();
            let v1 = s.components()[0].id;
            edit(s.component_mut(v1).unwrap(), inject.clone());
            let netlist = generate(&s);
            assert!(netlist.validation.has_errors(), "edit {i}");
            assert!(
                !netlist.text.lines().any(|l| l.starts_with(".control")),
                "edit {i}: {}",
                netlist.text
            );
        }
    }

    #[test]
    fn vdmos_parts_have_no_bulk_or_geometry() {
        let mut s = Schematic::new();
        let id = s.add_component(ComponentKind::Nmos, (0, 0));
        s.add_component(ComponentKind::Ground, (0, 3));
        s.add_label("d", (0, -3));
        s.add_label("g", (-3, 0));
        s.component_mut(id).unwrap().model = "Power".into();
        let mut store = ModelStore::default();
        store.save(None, ".model Power VDMOS(Vto=3 Kp=20)").unwrap();
        let text = generate_with(&s, &store, "").text;
        assert!(text.contains("\nM1 d g 0 Power M=1\n"), "{text}");
    }

    #[test]
    fn designators_must_be_plain_names() {
        for kind in ComponentKind::ALL {
            if kind == ComponentKind::Ground {
                continue;
            }
            let mut s = Schematic::new();
            let id = s.add_component(kind, (0, 0));
            let mut refused = |name: &str| {
                s.component_mut(id).unwrap().designator = name.into();
                let errors = generate(&s).validation.errors;
                errors.iter().any(|e| e.starts_with("invalid designator"))
            };
            let prefix = kind.prefix();
            assert!(!refused(&format!("{prefix}1")));
            assert!(!refused(&format!("{}_load2", prefix.to_lowercase())));
            for name in ["", "*#shell ls", ".include x", "LOAD-1", "é1"] {
                assert!(refused(name), "{kind:?} {name}");
            }
            assert!(refused(&format!("{prefix}1 a 0 1k")));
        }
    }

    #[test]
    fn op_amps_become_controlled_sources() {
        let mut s = Schematic::new();
        let id = s.add_component(ComponentKind::OpAmp, (0, 0));
        s.add_label("minus", (-3, -1));
        s.add_label("plus", (-3, 1));
        s.add_label("out", (3, 0));
        let text = generate(&s).text;
        assert!(text.contains("\nEU1 out 0 plus minus 100k\n"), "{text}");

        for bad in ["", "0", "-5", "lots"] {
            s.component_mut(id).unwrap().value = bad.into();
            let errors = generate(&s).validation.errors;
            assert!(
                errors.iter().any(|e| e.starts_with("U1: invalid gain")),
                "{errors:?}"
            );
        }
    }

    #[test]
    fn op_amp_models_become_subcircuit_calls() {
        let mut s = Schematic::new();
        for (x, model) in [(0, "LM358"), (20, "swapped"), (40, "Lm358")] {
            let id = s.add_component(ComponentKind::OpAmp, (x, 0));
            s.component_mut(id).unwrap().model = model.into();
        }
        let pins = [
            ("n", (-3, -1)),
            ("p", (-3, 1)),
            ("o", (3, 0)),
            ("vp", (0, -3)),
        ];
        for (name, pos) in pins {
            for x in [0, 20] {
                s.add_label(format!("{name}{x}"), (pos.0 + x, pos.1));
            }
        }
        let mut store = ModelStore::default();
        let card = ".subckt Swapped OUT IN- IN+ VEE VCC\nR1 OUT VEE 1k\n.ends";
        store.save(None, card).unwrap();
        let netlist = generate_with(&s, &store, "");
        let text = &netlist.text;
        // The bundled part's order is in+, in-, V+, V-, out.
        assert!(text.contains("\nXU1 p0 n0 vp0 net"), "{text}");
        assert!(text.contains(" o0 LM358\n"), "{text}");
        assert!(text.contains("\nXU2 o20 n20 p20 net"), "{text}");
        assert!(text.contains(" vp20 Swapped\n"), "{text}");
        assert_eq!(text.matches(".subckt LM358").count(), 1, "{text}");
        assert!(text.contains(card), "{text}");
        let warnings = &netlist.validation.warnings;
        assert!(
            warnings.contains(&"U1: pin V- is unconnected".to_string()),
            "{warnings:?}"
        );

        let errors = generate(&s).validation.errors;
        assert!(
            errors.contains(&"U2: unknown model 'swapped'".to_string()),
            "{errors:?}"
        );
    }

    #[test]
    fn op_amp_output_limits() {
        let mut s = Schematic::new();
        let id = s.add_component(ComponentKind::OpAmp, (0, 0));
        s.add_label("minus", (-3, -1));
        s.add_label("plus", (-3, 1));
        s.add_label("out", (3, 0));
        let mut limited = |min: &str, max: &str| {
            let u = s.component_mut(id).unwrap();
            (u.output_min, u.output_max) = (min.into(), max.into());
            generate(&s)
        };
        let text = limited("-12", "12").text;
        assert!(
            text.contains("\nBU1 out 0 V=0+12*tanh(100000*V(plus,minus)/12)\n"),
            "{text}"
        );
        let text = limited("0", "5").text;
        assert!(text.contains("V=2.5+2.5*tanh("), "{text}");

        for (min, max) in [
            ("", "12"),
            ("-12", ""),
            ("5", "5"),
            ("12", "-12"),
            ("a", "b"),
        ] {
            let errors = limited(min, max).validation.errors;
            assert!(
                errors.iter().any(|e| e.contains("invalid output limits")),
                "{min} {max}: {errors:?}"
            );
        }
    }

    #[test]
    fn mosfet_bulk_follows_an_ungrounded_source() {
        let mut s = Schematic::new();
        s.add_component(ComponentKind::Nmos, (0, 0));
        s.add_label("src", (0, 3));
        let text = generate(&s).text;
        assert!(text.contains(" src src 2N7000 "), "{text}");
    }

    #[test]
    fn transistor_parameter_problems_are_errors() {
        let mut s = Schematic::new();
        s.add_component(ComponentKind::Ground, (0, 3));
        let id = s.add_component(ComponentKind::Nmos, (0, 0));
        let m = s.component_mut(id).unwrap();
        m.model = "IRF9540".into();
        (m.width, m.length, m.multiplier) = ("0".into(), "x".into(), String::new());
        let errors = generate(&s).validation.errors;
        assert_eq!(
            errors,
            [
                "M1: model 'IRF9540' is for a different device type (P-channel MOSFET)",
                "M1: invalid width '0': use a positive number",
                "M1: invalid length 'x': use a positive number",
                "M1: invalid multiplier '': use a positive number",
            ]
        );
    }

    #[test]
    fn diode_model_and_area_problems_are_errors() {
        let (mut s, d1, _) = diode_chain();
        for (model, area, expected) in [
            ("", "1", "D1: no model selected"),
            ("NOPE", "1", "D1: unknown model 'NOPE'"),
            ("2N3904", "1", "D1: model '2N3904' is for a different"),
            ("1N4148", "0", "D1: invalid area '0'"),
            ("1N4148", "big", "D1: invalid area 'big'"),
        ] {
            let d = s.component_mut(d1).unwrap();
            d.model = model.into();
            d.area = area.into();
            let errors = generate(&s).validation.errors;
            assert_eq!(errors.len(), 1, "{errors:?}");
            assert!(errors[0].starts_with(expected), "{errors:?}");
        }
    }

    #[test]
    fn current_source_waveforms_compile() {
        let mut s = Schematic::new();
        s.add_component(ComponentKind::Ground, (0, 0));
        let i1 = s.add_component(ComponentKind::CurrentSource, (5, 0));
        assert!(s.add_wire((5, 3), (0, 3)).is_some());
        assert!(s.add_wire((0, 3), (0, 0)).is_some());
        s.component_mut(i1).unwrap().waveform = Some(Waveform::Sin(SinParams {
            offset: "0".into(),
            amplitude: "1m".into(),
            freq: "10k".into(),
            delay: "0".into(),
            theta: "0".into(),
        }));
        let text = generate(&s).text;
        assert!(
            text.contains("I1 net0 0 SIN(0 1m 10k 0 0) AC 1\n"),
            "{text}"
        );
    }
}
