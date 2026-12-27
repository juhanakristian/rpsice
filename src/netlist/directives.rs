//! Extra SPICE directives a user adds to the deck.
//!
//! Only directives that configure the simulator are let through. ngspice can
//! run shell commands from `.control` blocks (also in included files) and
//! start programs from some device models, so passing arbitrary lines on would
//! let an opened project file run commands on the user's machine.

const ALLOWED: [&str; 10] = [
    ".options", ".option", ".opt", ".ic", ".nodeset", ".temp", ".param", ".func", ".global",
    ".save",
];

const ANALYSES: [&str; 9] = [
    ".op", ".dc", ".ac", ".tran", ".noise", ".tf", ".pz", ".disto", ".sens",
];

/// Problems with the directives text, one message per offending line.
/// Comments (`*`), blank lines and `+` continuations are fine, but not `*#`:
/// ngspice runs the rest of such a line as a command.
pub fn check(text: &str) -> Vec<String> {
    let mut errors = Vec::new();
    // Whether a `+` line would continue one of these directives.
    let mut continues = false;
    for (i, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.starts_with("*#") {
            errors.push(format!(
                "directives line {}: '*#' starts an ngspice command: put a space after the '*'",
                i + 1
            ));
            continue;
        }
        if line.is_empty() || line.starts_with('*') {
            continue;
        }
        let word = line
            .split_whitespace()
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        let problem = if line.contains('\r') {
            "contains a stray line break".to_string()
        } else if line.starts_with('+') {
            if continues {
                continue;
            }
            "'+' has no directive to continue".to_string()
        } else if ALLOWED.contains(&word.as_str()) {
            continues = true;
            continue;
        } else if ANALYSES.contains(&word.as_str()) {
            format!("'{word}' is an analysis: enable it in the Simulate dialog")
        } else if word == ".model" {
            "'.model' cards belong in View → Models…".to_string()
        } else {
            format!(
                "'{word}' is not allowed here: use .options, .ic, .nodeset, .temp, .param, \
                 .func, .global or .save"
            )
        };
        continues = false;
        errors.push(format!("directives line {}: {problem}", i + 1));
    }
    errors
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simulator_settings_comments_and_continuations_pass() {
        let text = "* tighter\n\n.OPTIONS reltol=1e-4\n+ abstol=1p\n  .ic v(out)=0\n\
                    .nodeset v(a)=1\n.temp 50\n.param x=1\n";
        assert_eq!(check(text), Vec::<String>::new());
        assert!(check("").is_empty());
    }

    #[test]
    fn everything_else_is_refused() {
        for text in [
            ".control\nshell ls\n.endc",
            "  .CONTROL",
            ".include x.cir",
            ".inc x.cir",
            ".lib x.lib tt",
            ".end",
            ".model p d_process(process_file=\"x\")",
            "A1 [a] clk [b] p",
            "R9 a b 1k",
            "+ reltol=1",
            ".tran 1u 1m",
            ".temp 1\r.control",
            "*#shell ls",
            ".temp 1\n\t*#shell ls",
        ] {
            assert!(!check(text).is_empty(), "{text:?}");
        }
        assert_eq!(
            check(".temp 50\n.ac dec 10 1 1k"),
            ["directives line 2: '.ac' is an analysis: enable it in the Simulate dialog"]
        );
        // A refused line can't be continued either.
        assert_eq!(check(".include x\n+ y").len(), 2);
    }
}
