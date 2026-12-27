//! Device models: SPICE `.model` cards, op-amp `.subckt` blocks and the
//! bundled library.
//!
//! Only the name and type are interpreted; the card text is kept verbatim
//! for the netlist, so any parameter ngspice understands can be used. Model
//! names are case-insensitive, as in SPICE.

use std::sync::LazyLock;

use thiserror::Error;

use crate::schematic::ComponentKind;

mod store;
mod subcircuit;

pub use store::ModelStore;
pub use subcircuit::{OpAmpPin, with_pin_order};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelKind {
    Diode,
    Npn,
    Pnp,
    Nmos,
    Pmos,
    OpAmp,
}

impl ModelKind {
    /// Display label.
    pub fn label(self) -> &'static str {
        match self {
            ModelKind::Diode => "diode",
            ModelKind::Npn => "NPN",
            ModelKind::Pnp => "PNP",
            ModelKind::Nmos => "N-channel MOSFET",
            ModelKind::Pmos => "P-channel MOSFET",
            ModelKind::OpAmp => "op-amp",
        }
    }

    /// Compact label for lists.
    pub fn short_label(self) -> &'static str {
        match self {
            ModelKind::Diode => "D",
            ModelKind::Npn => "NPN",
            ModelKind::Pnp => "PNP",
            ModelKind::Nmos => "NMOS",
            ModelKind::Pmos => "PMOS",
            ModelKind::OpAmp => "op-amp",
        }
    }

    /// Whether a component of kind `device` can use this kind of model.
    pub fn accepts(self, device: ComponentKind) -> bool {
        matches!(
            (self, device),
            (ModelKind::Diode, ComponentKind::Diode)
                | (ModelKind::Npn, ComponentKind::Npn)
                | (ModelKind::Pnp, ComponentKind::Pnp)
                | (ModelKind::Nmos, ComponentKind::Nmos)
                | (ModelKind::Pmos, ComponentKind::Pmos)
                | (ModelKind::OpAmp, ComponentKind::OpAmp)
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ModelError {
    #[error("model card is empty")]
    Empty,
    #[error(
        "model must start with '.model <name> <type>(…)' or '.subckt <name> <pins>', found '{0}'"
    )]
    NotAModel(String),
    #[error("model name is missing: expected '.model <name> <type>(…)'")]
    MissingName,
    #[error("model '{0}' has no type: use D, NPN, PNP, NMOS, PMOS or VDMOS")]
    MissingType(String),
    #[error("model '{name}' has unsupported type '{found}': use D, NPN, PNP, NMOS, PMOS or VDMOS")]
    UnsupportedType { name: String, found: String },
    #[error("model '{0}' needs its parameters in parentheses, e.g. D(IS=1n)")]
    MissingParameters(String),
    #[error("model '{0}' has unbalanced parentheses")]
    UnbalancedParentheses(String),
    #[error("model '{name}' has unexpected text after the closing parenthesis: '{text}'")]
    TrailingText { name: String, text: String },
    #[error("line {line} must start with '+' to continue the model card: '{text}'")]
    BadContinuation { line: usize, text: String },
    #[error("line {0}: '*#' starts an ngspice command: put a space after the '*'")]
    CommandComment(usize),
    #[error("{0}")]
    Subcircuit(String),
    #[error("'{0}' is a bundled model: choose another name")]
    Reserved(String),
    #[error("this project already has a model named '{0}'")]
    Duplicate(String),
}

/// One parsed `.model` card or op-amp `.subckt` block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceModel {
    pub name: String,
    pub kind: ModelKind,
    /// A power MOSFET of ngspice's `VDMOS` type. Those have no separate bulk
    /// and no W/L.
    pub vdmos: bool,
    /// An op-amp subcircuit's nodes in its own order, with the pin each one
    /// goes to. Empty for `.model` cards.
    pub op_amp_pins: Vec<(String, OpAmpPin)>,
    /// The order of `op_amp_pins` is only the usual one, not a known one.
    pub pins_assumed: bool,
    /// Card text as written, without surrounding blank space.
    pub card: String,
}

impl DeviceModel {
    /// Parse the text of exactly one model card or subcircuit.
    pub fn parse(text: &str) -> Result<Self, ModelError> {
        if subcircuit::is_subcircuit(text) {
            let parsed = subcircuit::parse(text)?;
            return Ok(Self {
                name: parsed.name,
                kind: ModelKind::OpAmp,
                vdmos: false,
                op_amp_pins: parsed.pins,
                pins_assumed: parsed.pins_assumed,
                card: text.trim().replace("\r\n", "\n"),
            });
        }
        let card = text.trim();
        let logical = logical_line(card)?;

        let (keyword, rest) = split_token(&logical);
        if !keyword.eq_ignore_ascii_case(".model") {
            let first = card.lines().next().unwrap_or_default().trim();
            return Err(ModelError::NotAModel(first.to_string()));
        }
        let (name, rest) = split_token(rest);
        if name.is_empty() {
            return Err(ModelError::MissingName);
        }
        let name = name.to_string();
        let (type_name, params) = split_token(rest);
        if type_name.is_empty() {
            return Err(ModelError::MissingType(name));
        }
        let kind = match type_name.to_ascii_lowercase().as_str() {
            "d" => ModelKind::Diode,
            "npn" => ModelKind::Npn,
            "pnp" => ModelKind::Pnp,
            "nmos" => ModelKind::Nmos,
            "pmos" => ModelKind::Pmos,
            // VDMOS is N-channel unless flagged otherwise.
            "vdmos" if has_flag(params, "pchan") => ModelKind::Pmos,
            "vdmos" => ModelKind::Nmos,
            _ => {
                return Err(ModelError::UnsupportedType {
                    name,
                    found: type_name.to_string(),
                });
            }
        };
        check_parameters(&name, params)?;

        Ok(Self {
            name,
            kind,
            vdmos: type_name.eq_ignore_ascii_case("vdmos"),
            op_amp_pins: Vec::new(),
            pins_assumed: false,
            card: card.to_string(),
        })
    }

    /// The card's text with another model name.
    pub fn renamed(&self, name: &str) -> String {
        if self.kind == ModelKind::OpAmp {
            return subcircuit::renamed(&self.card, &self.name, name);
        }
        let (keyword, rest) = self.card.split_at(".model".len());
        format!("{keyword}{}", rest.replacen(&self.name, name, 1))
    }
}

/// Join a card's `+` continuations into one line, dropping blank lines,
/// `*` comment lines and `;` comments.
fn logical_line(card: &str) -> Result<String, ModelError> {
    let mut joined = String::new();
    for (i, raw) in card.lines().enumerate() {
        let line = raw.split(';').next().unwrap_or_default().trim();
        // ngspice runs the rest of such a line as a command.
        if line.starts_with("*#") {
            return Err(ModelError::CommandComment(i + 1));
        }
        if i == 0 {
            joined.push_str(line);
        } else if let Some(rest) = line.strip_prefix('+') {
            joined.push(' ');
            joined.push_str(rest);
        } else if !line.is_empty() && !line.starts_with('*') {
            return Err(ModelError::BadContinuation {
                line: i + 1,
                text: line.to_string(),
            });
        }
    }
    if joined.trim().is_empty() {
        return Err(ModelError::Empty);
    }
    Ok(joined)
}

/// Split off the first token, which ends at whitespace or `(`.
fn split_token(s: &str) -> (&str, &str) {
    let s = s.trim_start();
    let end = s
        .find(|c: char| c.is_whitespace() || c == '(')
        .unwrap_or(s.len());
    s.split_at(end)
}

fn has_flag(params: &str, flag: &str) -> bool {
    params
        .split(|c: char| c.is_whitespace() || matches!(c, '(' | ')' | ','))
        .any(|token| token.eq_ignore_ascii_case(flag))
}

/// Check that `params` is a single balanced `(…)` group.
fn check_parameters(name: &str, params: &str) -> Result<(), ModelError> {
    let params = params.trim();
    if !params.starts_with('(') {
        return Err(ModelError::MissingParameters(name.to_string()));
    }
    let mut depth = 0usize;
    for (i, c) in params.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            _ => {}
        }
        if depth == 0 {
            let trailing = params[i + 1..].trim();
            return if trailing.is_empty() {
                Ok(())
            } else if trailing.starts_with(')') {
                Err(ModelError::UnbalancedParentheses(name.to_string()))
            } else {
                Err(ModelError::TrailingText {
                    name: name.to_string(),
                    text: trailing.to_string(),
                })
            };
        }
    }
    Err(ModelError::UnbalancedParentheses(name.to_string()))
}

/// Editable source of the bundled cards, compiled into the binary.
const BUILTIN_SOURCE: &str = include_str!("builtin.lib");

static BUILTINS: LazyLock<Vec<DeviceModel>> = LazyLock::new(|| {
    split_cards(BUILTIN_SOURCE)
        .iter()
        .map(|card| {
            DeviceModel::parse(card).unwrap_or_else(|e| panic!("bundled model library: {e}"))
        })
        .collect()
});

/// Split library text into cards and subcircuits, leaving out comments and
/// blank lines.
fn split_cards(source: &str) -> Vec<String> {
    let mut cards: Vec<String> = Vec::new();
    for line in source.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('*') {
            continue;
        }
        match cards.last_mut() {
            Some(card) if line.starts_with('+') || is_open_subcircuit(card) => {
                card.push('\n');
                card.push_str(line);
            }
            _ => cards.push(line.to_string()),
        }
    }
    cards
}

fn is_open_subcircuit(card: &str) -> bool {
    let last = card.lines().next_back().unwrap_or_default();
    subcircuit::is_subcircuit(card) && !last.to_ascii_lowercase().starts_with(".ends")
}

/// All bundled models, in library order.
pub fn builtins() -> &'static [DeviceModel] {
    &BUILTINS
}

/// Look up a bundled model by name.
pub fn builtin(name: &str) -> Option<&'static DeviceModel> {
    builtins()
        .iter()
        .find(|m| m.name.eq_ignore_ascii_case(name))
}

/// Whether `name` belongs to a bundled model and so can't be redefined.
pub fn is_reserved(name: &str) -> bool {
    builtin(name).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_every_type_case_insensitively() {
        for (type_name, kind) in [
            ("d", ModelKind::Diode),
            ("D", ModelKind::Diode),
            ("npn", ModelKind::Npn),
            ("Pnp", ModelKind::Pnp),
            ("NMOS", ModelKind::Nmos),
            ("pmos", ModelKind::Pmos),
            ("VDMOS", ModelKind::Nmos),
        ] {
            let card = format!(".MODEL Part1 {type_name}(A=1)");
            let model = DeviceModel::parse(&card).unwrap();
            assert_eq!(model.name, "Part1");
            assert_eq!(model.kind, kind, "{type_name}");
            assert_eq!(model.card, card);
        }
    }

    #[test]
    fn p_channel_vdmos_is_pmos() {
        let model = DeviceModel::parse(".model X VDMOS(pchan Vto=-3)").unwrap();
        assert_eq!(model.kind, ModelKind::Pmos);
    }

    #[test]
    fn keeps_multi_line_cards_verbatim() {
        let card = ".model X D (IS=1n ; saturation current\n* note\n\n  + RS=1\n+ BV=100)";
        let model = DeviceModel::parse(&format!("\n\n{card}\n")).unwrap();
        assert_eq!(model.name, "X");
        assert_eq!(model.card, card);
        // The parameter list may also start on a continuation line.
        assert!(DeviceModel::parse(".model X D\n+ (IS=1n)").is_ok());
        assert!(DeviceModel::parse(".model X D()").is_ok());
    }

    #[test]
    fn rejects_malformed_cards() {
        use ModelError::*;
        let x = || "X".to_string();
        for (card, expected) in [
            ("", Empty),
            (" \n ", Empty),
            ("R1 a b 1k", NotAModel("R1 a b 1k".into())),
            (".models X D(IS=1)", NotAModel(".models X D(IS=1)".into())),
            (".model", MissingName),
            (".model (IS=1)", MissingName),
            (".model X", MissingType(x())),
            (".model X(IS=1)", MissingType(x())),
            (
                ".model X NJF(BETA=1)",
                UnsupportedType {
                    name: x(),
                    found: "NJF".into(),
                },
            ),
            (".model X D", MissingParameters(x())),
            (".model X D IS=1", MissingParameters(x())),
            (".model X D(IS=1", UnbalancedParentheses(x())),
            (".model X D(IS=1))", UnbalancedParentheses(x())),
            (
                ".model X D(IS=1) RS=2",
                TrailingText {
                    name: x(),
                    text: "RS=2".into(),
                },
            ),
            (
                ".model X D(IS=1\nRS=2)",
                BadContinuation {
                    line: 2,
                    text: "RS=2)".into(),
                },
            ),
            (".model X D(IS=1)\n *#shell ls", CommandComment(2)),
            (
                ".model X D(IS=1)\n.model Y D(IS=1)",
                BadContinuation {
                    line: 2,
                    text: ".model Y D(IS=1)".into(),
                },
            ),
        ] {
            assert_eq!(DeviceModel::parse(card), Err(expected), "{card:?}");
        }
    }

    #[test]
    fn models_accept_only_their_own_device() {
        let kinds = [
            (ModelKind::Diode, ComponentKind::Diode),
            (ModelKind::Npn, ComponentKind::Npn),
            (ModelKind::Pnp, ComponentKind::Pnp),
            (ModelKind::Nmos, ComponentKind::Nmos),
            (ModelKind::Pmos, ComponentKind::Pmos),
            (ModelKind::OpAmp, ComponentKind::OpAmp),
        ];
        for (model, own) in kinds {
            for device in ComponentKind::ALL {
                assert_eq!(model.accepts(device), device == own);
            }
        }
    }

    #[test]
    fn bundled_library_has_the_expected_parts() {
        let parts: Vec<_> = builtins()
            .iter()
            .map(|m| (m.name.as_str(), m.kind))
            .collect();
        assert_eq!(
            parts,
            [
                ("1N4148", ModelKind::Diode),
                ("1N4007", ModelKind::Diode),
                ("2N3904", ModelKind::Npn),
                ("2N3906", ModelKind::Pnp),
                ("2N7000", ModelKind::Nmos),
                ("IRF540", ModelKind::Nmos),
                ("IRF9540", ModelKind::Pmos),
                ("LM358", ModelKind::OpAmp),
                ("TL072", ModelKind::OpAmp),
            ]
        );
        assert!(is_reserved("irf540"));
        assert!(!is_reserved("MyDiode"));
    }

    #[test]
    fn default_models_exist_and_fit_their_device() {
        for kind in ComponentKind::ALL {
            let name = kind.default_model();
            assert_eq!(!name.is_empty(), kind.is_nonlinear(), "{kind:?}");
            if kind.is_nonlinear() {
                assert!(builtin(name).unwrap().kind.accepts(kind), "{kind:?}");
            }
        }
    }
}
