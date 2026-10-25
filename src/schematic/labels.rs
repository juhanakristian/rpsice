//! Net-label naming rules and validation.
//!
//! Labels are case-insensitive (SPICE node-name semantics). `0` and
//! `net<digits>` are reserved because ground and auto-names use them.

use std::collections::HashSet;

use super::nets::NetMap;
use super::{ComponentKind, Schematic};

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Validation {
    pub errors: Vec<String>,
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

/// Legal SPICE-ish node name: a letter or underscore, then letters, digits
/// or underscores.
pub fn is_valid_name(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() || c == '_' => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// `0` (ground) and `net<digits>` (auto names) are reserved.
pub fn is_reserved_name(name: &str) -> bool {
    if name == "0" {
        return true;
    }
    let lower = name.to_ascii_lowercase();
    match lower.strip_prefix("net") {
        Some(rest) => !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit()),
        None => false,
    }
}

/// Check all labels against the naming, conflict, ground and attachment
/// rules.
pub fn validate(s: &Schematic, map: &NetMap) -> Validation {
    let mut validation = Validation::default();

    for label in s.labels() {
        if is_reserved_name(&label.name) {
            validation.errors.push(format!(
                "label '{}' is reserved (0 and net<digits> are auto-assigned)",
                label.name
            ));
        } else if !is_valid_name(&label.name) {
            validation.errors.push(format!(
                "invalid label name '{}': use letters, digits and underscores, \
                 starting with a letter or underscore",
                label.name
            ));
        }
    }

    for net in &map.nets {
        let labels: Vec<&str> = net
            .labels
            .iter()
            .filter_map(|&id| s.label(id))
            .map(|l| l.name.as_str())
            .collect();
        if labels.is_empty() {
            continue;
        }

        let is_ground = net.pins.iter().any(|&(cid, _)| {
            s.component(cid)
                .is_some_and(|c| c.kind == ComponentKind::Ground)
        });
        if is_ground {
            let quoted: Vec<String> = labels.iter().map(|n| format!("'{n}'")).collect();
            validation.errors.push(format!(
                "label {} is on the ground net; node 0 is reserved",
                quoted.join(", ")
            ));
        }

        let mut seen = HashSet::new();
        let mut distinct = Vec::new();
        for name in &labels {
            if seen.insert(name.to_ascii_lowercase()) {
                distinct.push(*name);
            }
        }
        if distinct.len() > 1 {
            let quoted: Vec<String> = distinct.iter().map(|n| format!("'{n}'")).collect();
            validation.errors.push(format!(
                "conflicting labels on one net: {}",
                quoted.join(", ")
            ));
        }

        if net.wires.is_empty() && net.pins.is_empty() {
            for name in labels {
                validation
                    .warnings
                    .push(format!("label '{name}' is not attached to a net"));
            }
        }
    }

    for (name, groups) in &map.merged_label_groups {
        validation
            .warnings
            .push(format!("label '{name}' joins {groups} separate nets"));
    }

    validation
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schematic::nets::compute_nets;
    use crate::schematic::{ComponentKind, GridPos, Schematic};

    fn wire(s: &mut Schematic, a: GridPos, b: GridPos) {
        assert!(s.add_wire(a, b).is_some());
    }

    #[test]
    fn name_rules() {
        for name in ["in", "out_1", "_probe", "vout2"] {
            assert!(is_valid_name(name), "{name} should be valid");
        }
        for name in ["", "1in", "a-b", "a b", "µ", "net0"] {
            // net0 is *valid* by shape but reserved below.
            if name != "net0" {
                assert!(!is_valid_name(name), "{name} should be invalid");
            }
        }
        for name in ["0", "net0", "NET12", "net"] {
            assert_eq!(is_reserved_name(name), name != "net", "{name}");
        }
    }

    #[test]
    fn valid_unique_labels_are_clean() {
        let mut s = Schematic::new();
        wire(&mut s, (0, 0), (10, 0));
        s.add_label("out", (5, 0));
        assert_eq!(validate(&s, &compute_nets(&s)), Validation::default());
    }

    #[test]
    fn reserved_name_is_an_error() {
        let mut s = Schematic::new();
        wire(&mut s, (0, 0), (10, 0));
        s.add_label("net3", (5, 0));
        let v = validate(&s, &compute_nets(&s));
        assert!(v.errors.iter().any(|e| e.contains("reserved")), "{v:?}");
    }

    #[test]
    fn invalid_name_is_an_error() {
        let mut s = Schematic::new();
        wire(&mut s, (0, 0), (10, 0));
        s.add_label("1out", (5, 0));
        let v = validate(&s, &compute_nets(&s));
        assert!(
            v.errors.iter().any(|e| e.contains("invalid label")),
            "{v:?}"
        );
    }

    #[test]
    fn conflicting_labels_on_one_net_are_an_error() {
        let mut s = Schematic::new();
        wire(&mut s, (0, 0), (10, 0));
        s.add_label("a", (2, 0));
        s.add_label("b", (8, 0));
        let v = validate(&s, &compute_nets(&s));
        assert!(!v.is_clean());
        assert!(
            v.errors.iter().any(|e| e.contains("conflicting labels")),
            "{v:?}"
        );
    }

    #[test]
    fn same_name_in_different_case_on_one_net_is_fine() {
        let mut s = Schematic::new();
        wire(&mut s, (0, 0), (10, 0));
        s.add_label("OUT", (2, 0));
        s.add_label("out", (8, 0));
        assert_eq!(validate(&s, &compute_nets(&s)), Validation::default());
    }

    #[test]
    fn label_on_ground_is_an_error() {
        let mut s = Schematic::new();
        s.add_component(ComponentKind::Ground, (0, 0));
        wire(&mut s, (0, 0), (10, 0));
        s.add_label("gnd", (5, 0));
        let v = validate(&s, &compute_nets(&s));
        assert!(v.errors.iter().any(|e| e.contains("ground net")), "{v:?}");
    }

    #[test]
    fn detached_label_is_a_warning() {
        let mut s = Schematic::new();
        s.add_label("orphan", (50, 50));
        let v = validate(&s, &compute_nets(&s));
        assert!(v.errors.is_empty(), "{v:?}");
        assert_eq!(v.warnings.len(), 1, "{v:?}");
        assert!(v.warnings[0].contains("not attached"), "{v:?}");
    }

    #[test]
    fn merging_disjoint_nets_warns() {
        let mut s = Schematic::new();
        wire(&mut s, (0, 0), (5, 0));
        wire(&mut s, (0, 10), (5, 10));
        s.add_label("OUT", (2, 0));
        s.add_label("out", (2, 10));
        let v = validate(&s, &compute_nets(&s));
        assert!(v.errors.is_empty(), "{v:?}");
        assert!(
            v.warnings
                .iter()
                .any(|w| w.contains("joins 2 separate nets")),
            "{v:?}"
        );
    }
}
