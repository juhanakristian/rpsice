//! Op-amp `.subckt` blocks: safety check and pin matching.
//!
//! ngspice runs shell commands from `.control` blocks, `*#` lines and
//! included files, and some code models start programs, so only circuit
//! elements and a few harmless dot lines are let through.

use super::{ModelError, split_token};

/// What a subcircuit's node is connected to on the op-amp symbol.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpAmpPin {
    InPlus,
    InMinus,
    SupplyPlus,
    SupplyMinus,
    Out,
}

impl OpAmpPin {
    /// Every pin, in the order most manufacturers list them.
    pub const USUAL_ORDER: [OpAmpPin; 5] = [
        OpAmpPin::InPlus,
        OpAmpPin::InMinus,
        OpAmpPin::SupplyPlus,
        OpAmpPin::SupplyMinus,
        OpAmpPin::Out,
    ];

    pub fn label(self) -> &'static str {
        match self {
            OpAmpPin::InPlus => "in+",
            OpAmpPin::InMinus => "in-",
            OpAmpPin::SupplyPlus => "V+",
            OpAmpPin::SupplyMinus => "V-",
            OpAmpPin::Out => "out",
        }
    }

    /// Index among an op-amp component's pins.
    pub fn component_pin(self) -> usize {
        match self {
            OpAmpPin::InMinus => 0,
            OpAmpPin::InPlus => 1,
            OpAmpPin::Out => 2,
            OpAmpPin::SupplyPlus => 3,
            OpAmpPin::SupplyMinus => 4,
        }
    }

    fn from_label(label: &str) -> Option<Self> {
        Self::USUAL_ORDER
            .into_iter()
            .find(|pin| pin.label().eq_ignore_ascii_case(label))
    }

    /// The pin a node is obviously named after.
    fn from_node_name(node: &str) -> Option<Self> {
        Some(match node.to_ascii_lowercase().as_str() {
            "in+" | "+in" | "inp" | "vin+" | "vinp" | "inplus" | "non_inverting" => {
                OpAmpPin::InPlus
            }
            "in-" | "-in" | "inn" | "inm" | "vin-" | "vinn" | "inminus" | "inverting" => {
                OpAmpPin::InMinus
            }
            "v+" | "vcc" | "vdd" | "vcc+" | "vs+" | "+vs" => OpAmpPin::SupplyPlus,
            "v-" | "vee" | "vss" | "vcc-" | "vs-" | "-vs" | "gnd" => OpAmpPin::SupplyMinus,
            "out" | "vout" | "output" | "vo" => OpAmpPin::Out,
            _ => return None,
        })
    }
}

/// Comment line that records the pin order when the user has set it.
const PINS_COMMENT: &str = "* rspice pins:";

/// A checked block: its name and its nodes with the pins they go to.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Subcircuit {
    pub name: String,
    pub pins: Vec<(String, OpAmpPin)>,
    /// Neither the text nor the node names say which pin is which.
    pub pins_assumed: bool,
}

/// Whether `text` holds a subcircuit rather than a `.model` card, going by
/// its first line that isn't a comment.
pub(super) fn is_subcircuit(text: &str) -> bool {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.starts_with('*'))
        .is_some_and(|line| split_token(line).0.eq_ignore_ascii_case(".subckt"))
}

pub(super) fn parse(text: &str) -> Result<Subcircuit, ModelError> {
    let lines = logical_lines(text)?;
    let mut lines = lines.iter();
    let (_, header) = lines.next().ok_or(ModelError::Empty)?;
    let (name, nodes) = parse_header(header)?;
    let fail = |problem: String| ModelError::Subcircuit(format!("subcircuit '{name}': {problem}"));

    let mut depth = 1;
    for (number, line) in lines {
        let fail = |problem: String| fail(format!("line {number}: {problem}"));
        if depth == 0 {
            return Err(fail(
                "unexpected text after .ends: add one subcircuit at a time".to_string(),
            ));
        }
        check_line(line).map_err(fail)?;
        match first_word(line).as_str() {
            ".subckt" => depth += 1,
            ".ends" => depth -= 1,
            _ => {}
        }
    }
    if depth > 0 {
        return Err(fail("the closing .ends line is missing".to_string()));
    }

    if nodes.len() != 5 {
        return Err(fail(format!(
            "has {} pins, but an op-amp needs 5: in+, in-, V+, V- and out",
            nodes.len()
        )));
    }
    let recorded = text
        .lines()
        .find_map(pins_in_comment)
        .transpose()
        .map_err(fail)?;
    let named = || {
        let pins: Vec<OpAmpPin> = nodes
            .iter()
            .filter_map(|node| OpAmpPin::from_node_name(node))
            .collect();
        is_complete(&pins).then_some(pins)
    };
    let known = recorded.or_else(named);
    let pins_assumed = known.is_none();
    let order = known.unwrap_or_else(|| OpAmpPin::USUAL_ORDER.to_vec());
    Ok(Subcircuit {
        pins: nodes.into_iter().zip(order).collect(),
        name,
        pins_assumed,
    })
}

/// `text` with the pin order recorded in it, replacing an earlier one.
pub fn with_pin_order(text: &str, order: &[OpAmpPin]) -> String {
    let labels: Vec<&str> = order.iter().map(|pin| pin.label()).collect();
    let mut lines = vec![format!("{PINS_COMMENT} {}", labels.join(" "))];
    lines.extend(
        text.trim()
            .lines()
            .filter(|line| pins_in_comment(line).is_none())
            .map(str::to_string),
    );
    lines.join("\n")
}

/// `text` with the subcircuit's own name changed from `old` to `new`.
pub(super) fn renamed(text: &str, old: &str, new: &str) -> String {
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    let is = |line: &String, word: &str| first_word(line.trim()) == word;
    if let Some(i) = lines.iter().position(|line| is(line, ".subckt")) {
        lines[i] = lines[i].replacen(old, new, 1);
    }
    if let Some(i) = lines.iter().rposition(|line| is(line, ".ends")) {
        lines[i] = lines[i].replacen(old, new, 1);
    }
    lines.join("\n")
}

fn is_complete(pins: &[OpAmpPin]) -> bool {
    pins.len() == 5 && OpAmpPin::USUAL_ORDER.iter().all(|pin| pins.contains(pin))
}

/// The pin order if `line` is a pins comment.
fn pins_in_comment(line: &str) -> Option<Result<Vec<OpAmpPin>, String>> {
    let line = line.trim();
    let start = line.get(..PINS_COMMENT.len())?;
    if !start.eq_ignore_ascii_case(PINS_COMMENT) {
        return None;
    }
    let pins: Vec<OpAmpPin> = line[PINS_COMMENT.len()..]
        .split_whitespace()
        .filter_map(OpAmpPin::from_label)
        .collect();
    Some(if is_complete(&pins) {
        Ok(pins)
    } else {
        Err(format!(
            "'{PINS_COMMENT}' must list in+, in-, V+, V- and out once each"
        ))
    })
}

/// Lines without comments, with `+` continuations joined, and the number of
/// the text line each starts on.
fn logical_lines(text: &str) -> Result<Vec<(usize, String)>, ModelError> {
    let mut lines: Vec<(usize, String)> = Vec::new();
    for (i, raw) in text.lines().enumerate() {
        let number = i + 1;
        if raw.chars().any(|c| c.is_control() && c != '\t') {
            return Err(ModelError::Subcircuit(format!(
                "line {number} contains a control character"
            )));
        }
        let line = raw.trim();
        // ngspice runs the rest of such a line as a command.
        if line.starts_with("*#") {
            return Err(ModelError::CommandComment(number));
        }
        if line.starts_with('*') {
            continue;
        }
        let line = line.split(';').next().unwrap_or_default().trim();
        if line.is_empty() {
            continue;
        }
        match (line.strip_prefix('+'), lines.last_mut()) {
            (Some(rest), Some((_, last))) => {
                last.push(' ');
                last.push_str(rest);
            }
            _ => lines.push((number, line.to_string())),
        }
    }
    Ok(lines)
}

/// Name and nodes of a `.subckt` line, leaving out its parameters.
fn parse_header(header: &str) -> Result<(String, Vec<String>), ModelError> {
    let spaced = header.replace('=', " = ");
    let words: Vec<&str> = spaced.split_whitespace().skip(1).collect();
    let end = words
        .iter()
        .position(|w| w.to_ascii_lowercase().starts_with("params:"))
        // The word before the first '=' is a parameter's name.
        .or_else(|| words.iter().position(|w| *w == "=").map(|i| i.max(1) - 1))
        .unwrap_or(words.len());
    match words[..end].split_first() {
        Some((name, nodes)) => Ok((
            name.to_string(),
            nodes.iter().map(|n| n.to_string()).collect(),
        )),
        None => Err(ModelError::Subcircuit(
            "subcircuit name is missing: expected '.subckt <name> <pins>'".to_string(),
        )),
    }
}

fn first_word(line: &str) -> String {
    split_token(line).0.to_ascii_lowercase()
}

/// Dot lines that are safe inside a subcircuit; `.model` is checked further.
const ALLOWED_DOT_LINES: [&str; 7] = [
    ".model", ".param", ".func", ".ic", ".nodeset", ".subckt", ".ends",
];

/// Element letters that are plain circuit elements. Missing on purpose: `A`
/// and `N` (code models, some of which start programs or read files).
const ALLOWED_ELEMENTS: &str = "rclkviefghbdqjmzswtx";

/// Model types of the elements above.
const ALLOWED_MODEL_TYPES: [&str; 18] = [
    "d", "npn", "pnp", "nmos", "pmos", "vdmos", "njf", "pjf", "nmf", "pmf", "r", "res", "c", "l",
    "ind", "sw", "csw", "ltra",
];

fn check_line(line: &str) -> Result<(), String> {
    let word = first_word(line);
    if !word.starts_with('.') {
        return if word.starts_with(|c| ALLOWED_ELEMENTS.contains(c)) {
            Ok(())
        } else {
            Err(format!("'{word}' is not a supported circuit element"))
        };
    }
    if !ALLOWED_DOT_LINES.contains(&word.as_str()) {
        return Err(format!("'{word}' is not allowed in a subcircuit"));
    }
    if word == ".model" {
        let (_, rest) = split_token(line);
        let (_, rest) = split_token(rest);
        let found = first_word(rest);
        if !ALLOWED_MODEL_TYPES.contains(&found.as_str()) {
            return Err(format!("model type '{found}' is not supported"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::OpAmpPin::*;
    use super::*;

    const HEADER: &str = ".subckt AMP 1 2 3 4 5\n";

    fn with_body(body: &str) -> String {
        format!("{HEADER}{body}\n.ends")
    }

    fn order(text: &str) -> (Vec<OpAmpPin>, bool) {
        let sub = parse(text).unwrap();
        (sub.pins.iter().map(|p| p.1).collect(), sub.pins_assumed)
    }

    #[test]
    fn accepts_manufacturer_style_blocks() {
        let text = "* AMP macromodel\r\n* pins: whatever\r\n\r\n\
                    .SUBCKT AMP 1 2 3 4 5 PARAMS: GAIN=1\r\n\
                    + K = 2\r\n*\r\n  C1 11 12 5E-12 ; note\r\n\
                    EGND 99 0 POLY(2) (3,0) (4,0) 0\r\n+ .5 .5\r\n\
                    Q1 11 2 13 QX\r\n.param x=1\r\n\
                    .subckt inner a b\r\nR1 a b 1k\r\n.ends\r\nX1 1 2 inner\r\n\
                    .MODEL QX PNP(IS=1f\r\n+ BF=250)\r\n.ENDS AMP\r\n* bye\r\n";
        assert!(is_subcircuit(text));
        let sub = parse(text).unwrap();
        assert_eq!(sub.name, "AMP");
        assert_eq!(sub.pins.len(), 5);
        assert!(!is_subcircuit(".model X D(IS=1)"));
    }

    #[test]
    fn refuses_anything_that_could_run_commands() {
        for body in [
            ".control\nshell ls\n.endc",
            "  .CONTROL",
            ".include x",
            ".inc x",
            ".lib x tt",
            ".if (1)",
            ".end",
            ".options x",
            "*#shell ls",
            "\t*#shell ls",
            "A1 [1] clk [2] p",
            "N1 1 2 m",
            ".model p d_process(process_file=\"x\")",
            ".model p\n+ d_process(process_file=\"x\")",
            ".model p",
            "R1 1 2 1k\r.control",
            "R1 1 2 1k\u{b}.control",
            "* x\r*#shell ls",
            "`ls`",
        ] {
            assert!(parse(&with_body(body)).is_err(), "{body:?}");
        }
        assert!(parse(&format!("*#shell ls\n{}", with_body("R1 1 2 1"))).is_err());
        assert!(parse(&format!("{}\n*#shell ls", with_body("R1 1 2 1"))).is_err());
        assert!(parse(&format!("{}\n.include x", with_body("R1 1 2 1"))).is_err());
        assert!(parse(&format!("{}\n+ x\n.include x", with_body("R1 1 2 1"))).is_err());
    }

    #[test]
    fn explains_malformed_blocks() {
        for (text, expected) in [
            (".subckt", "name is missing"),
            (".subckt A 1 2 3\n.ends", "has 3 pins"),
            (".subckt A 1 2 3 4 5\nR1 1 2 1k", ".ends line is missing"),
            (".subckt A 1 2 3 4 5\n.ends\nR1 1 2 1", "line 3: unexpected"),
            (
                "* rspice pins: in+ in- V+ V- in+\n.subckt A 1 2 3 4 5\n.ends",
                "once each",
            ),
        ] {
            let error = parse(text).unwrap_err().to_string();
            assert!(error.contains(expected), "{text:?}: {error}");
        }
    }

    #[test]
    fn pins_come_from_the_comment_then_the_names_then_the_usual_order() {
        let usual = OpAmpPin::USUAL_ORDER.to_vec();
        assert_eq!(order(&with_body("R1 1 2 1")), (usual, true));

        let named = ".subckt A OUT IN- IN+ VCC VEE\n.ends";
        let expected = vec![Out, InMinus, InPlus, SupplyPlus, SupplyMinus];
        assert_eq!(order(named), (expected, false));

        let reordered = vec![SupplyMinus, Out, InPlus, InMinus, SupplyPlus];
        let text = with_pin_order(named, &reordered);
        assert_eq!(order(&text), (reordered, false));
        // Setting it again replaces the line.
        let text = with_pin_order(&text, &OpAmpPin::USUAL_ORDER);
        assert_eq!(text.matches("rspice pins").count(), 1);
        assert_eq!(order(&text), (OpAmpPin::USUAL_ORDER.to_vec(), false));
    }

    #[test]
    fn renaming_leaves_nested_blocks_alone() {
        let text = "* AMP\n.subckt AMP 1 2 3 4 5\n.subckt AMPX a b\n.ends AMPX\n.ends AMP";
        let text = renamed(text, "AMP", "AMP_2");
        assert_eq!(
            text,
            "* AMP\n.subckt AMP_2 1 2 3 4 5\n.subckt AMPX a b\n.ends AMPX\n.ends AMP_2"
        );
    }
}
