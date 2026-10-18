//! Analysis configuration and `.op`/`.dc`/`.ac`/`.tran` line generation.

use serde::{Deserialize, Serialize};

use crate::netlist::parse_value;
use crate::schematic::Schematic;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SweepType {
    Decade,
    Octave,
    Linear,
}

impl SweepType {
    /// SPICE `.ac` sweep token.
    pub fn code(self) -> &'static str {
        match self {
            SweepType::Decade => "dec",
            SweepType::Octave => "oct",
            SweepType::Linear => "lin",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TranAnalysis {
    pub enabled: bool,
    pub step: String,
    pub stop: String,
    pub uic: bool,
}

impl Default for TranAnalysis {
    fn default() -> Self {
        Self {
            enabled: true,
            step: "1u".to_string(),
            stop: "10m".to_string(),
            uic: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AcAnalysis {
    pub enabled: bool,
    pub sweep: SweepType,
    pub points: String,
    pub start: String,
    pub stop: String,
}

impl Default for AcAnalysis {
    fn default() -> Self {
        Self {
            enabled: false,
            sweep: SweepType::Decade,
            points: "10".to_string(),
            start: "1".to_string(),
            stop: "1meg".to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DcAnalysis {
    pub enabled: bool,
    pub source: String,
    pub start: String,
    pub stop: String,
    pub step: String,
}

impl Default for DcAnalysis {
    fn default() -> Self {
        Self {
            enabled: false,
            source: String::new(),
            start: "0".to_string(),
            stop: "1".to_string(),
            step: "0.1".to_string(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Analyses {
    pub op: bool,
    pub tran: TranAnalysis,
    pub ac: AcAnalysis,
    pub dc: DcAnalysis,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnalysisKind {
    Op,
    Dc,
    Ac,
    Tran,
}

impl AnalysisKind {
    /// Fixed display/run order.
    pub const ALL: [AnalysisKind; 4] = [
        AnalysisKind::Op,
        AnalysisKind::Dc,
        AnalysisKind::Ac,
        AnalysisKind::Tran,
    ];

    /// Short tab title.
    pub fn title(self) -> &'static str {
        match self {
            AnalysisKind::Op => "OP",
            AnalysisKind::Dc => "DC",
            AnalysisKind::Ac => "AC",
            AnalysisKind::Tran => "TRAN",
        }
    }

    /// The SPICE analysis line for this analysis.
    pub fn spice_line(self, a: &Analyses) -> String {
        match self {
            AnalysisKind::Op => ".op".to_string(),
            AnalysisKind::Dc => format!(
                ".dc {} {} {} {}",
                a.dc.source.trim(),
                a.dc.start.trim(),
                a.dc.stop.trim(),
                a.dc.step.trim()
            ),
            AnalysisKind::Ac => format!(
                ".ac {} {} {} {}",
                a.ac.sweep.code(),
                a.ac.points.trim(),
                a.ac.start.trim(),
                a.ac.stop.trim()
            ),
            AnalysisKind::Tran => {
                let mut line = format!(".tran {} {}", a.tran.step.trim(), a.tran.stop.trim());
                if a.tran.uic {
                    line.push_str(" uic");
                }
                line
            }
        }
    }
}

impl Analyses {
    /// Enabled analyses in [`AnalysisKind::ALL`] order.
    pub fn enabled(&self) -> Vec<AnalysisKind> {
        AnalysisKind::ALL
            .into_iter()
            .filter(|kind| match kind {
                AnalysisKind::Op => self.op,
                AnalysisKind::Dc => self.dc.enabled,
                AnalysisKind::Ac => self.ac.enabled,
                AnalysisKind::Tran => self.tran.enabled,
            })
            .collect()
    }
}

/// Check enabled analyses for problems a user can fix (missing source,
/// unparseable numbers, empty sweeps).
pub fn validate(s: &Schematic, a: &Analyses) -> Vec<String> {
    let mut errors = Vec::new();

    if a.tran.enabled {
        positive("TRAN step", &a.tran.step, &mut errors);
        positive("TRAN stop time", &a.tran.stop, &mut errors);
    }

    if a.ac.enabled {
        if a.ac.points.trim().parse::<u32>().map_or(true, |n| n == 0) {
            errors.push("AC points must be a positive integer".to_string());
        }
        let start = number("AC start frequency", &a.ac.start, &mut errors);
        let stop = number("AC stop frequency", &a.ac.stop, &mut errors);
        if let (Some(start), Some(stop)) = (start, stop) {
            if start <= 0.0 || stop <= 0.0 {
                errors.push("AC frequencies must be positive".to_string());
            } else if start >= stop {
                errors.push("AC stop frequency must be greater than start".to_string());
            }
        }
    }

    if a.dc.enabled {
        let source = a.dc.source.trim();
        if source.is_empty() {
            errors.push("DC sweep: choose a source (e.g. V1)".to_string());
        } else if !s
            .components()
            .iter()
            .any(|c| c.kind.is_source() && c.designator == source)
        {
            errors.push(format!(
                "DC sweep: source '{source}' not found on the schematic"
            ));
        }
        number("DC sweep start", &a.dc.start, &mut errors);
        number("DC sweep stop", &a.dc.stop, &mut errors);
        if let Some(step) = number("DC sweep step", &a.dc.step, &mut errors)
            && step == 0.0
        {
            errors.push("DC sweep step must not be zero".to_string());
        }
    }

    errors
}

fn number(label: &str, text: &str, errors: &mut Vec<String>) -> Option<f64> {
    match parse_value(text) {
        Some(v) => Some(v),
        None => {
            errors.push(format!("{label} '{text}' is not a number"));
            None
        }
    }
}

fn positive(label: &str, text: &str, errors: &mut Vec<String>) -> Option<f64> {
    let v = number(label, text, errors)?;
    if v <= 0.0 {
        errors.push(format!("{label} must be positive"));
        return None;
    }
    Some(v)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schematic::ComponentKind;

    fn with_source() -> Schematic {
        let mut s = Schematic::new();
        s.add_component(ComponentKind::VoltageSource, (0, 0)); // V1
        s
    }

    #[test]
    fn default_analyses_enable_only_transient() {
        let a = Analyses::default();
        assert_eq!(a.enabled(), vec![AnalysisKind::Tran]);
        assert_eq!(AnalysisKind::Tran.spice_line(&a), ".tran 1u 10m uic");
    }

    #[test]
    fn tran_line_honours_uic() {
        let mut a = Analyses::default();
        a.tran.uic = false;
        assert_eq!(AnalysisKind::Tran.spice_line(&a), ".tran 1u 10m");
        a.tran.step = " 100n ".to_string();
        a.tran.stop = "5m".to_string();
        assert_eq!(AnalysisKind::Tran.spice_line(&a), ".tran 100n 5m");
    }

    #[test]
    fn ac_line_uses_sweep_codes() {
        let mut a = Analyses::default();
        a.ac.enabled = true;
        for (sweep, code) in [
            (SweepType::Decade, "dec"),
            (SweepType::Octave, "oct"),
            (SweepType::Linear, "lin"),
        ] {
            a.ac.sweep = sweep;
            assert_eq!(
                AnalysisKind::Ac.spice_line(&a),
                format!(".ac {code} 10 1 1meg")
            );
        }
    }

    #[test]
    fn dc_line_uses_source_and_params() {
        let mut a = Analyses::default();
        a.dc.enabled = true;
        a.dc.source = "V1".to_string();
        assert_eq!(AnalysisKind::Dc.spice_line(&a), ".dc V1 0 1 0.1");
        assert_eq!(AnalysisKind::Op.spice_line(&a), ".op");
    }

    #[test]
    fn enabled_keeps_fixed_order() {
        let a = Analyses {
            op: true,
            dc: DcAnalysis {
                enabled: true,
                source: "V1".to_string(),
                ..Default::default()
            },
            ac: AcAnalysis {
                enabled: true,
                ..Default::default()
            },
            ..Default::default()
        };
        assert_eq!(
            a.enabled(),
            vec![
                AnalysisKind::Op,
                AnalysisKind::Dc,
                AnalysisKind::Ac,
                AnalysisKind::Tran
            ]
        );
    }

    #[test]
    fn validation_reports_dc_source_problems() {
        let mut a = Analyses::default();
        a.dc.enabled = true;
        let errors = validate(&with_source(), &a);
        assert!(
            errors.iter().any(|e| e.contains("choose a source")),
            "{errors:?}"
        );

        a.dc.source = "V9".to_string();
        let errors = validate(&with_source(), &a);
        assert!(errors.iter().any(|e| e.contains("V9")), "{errors:?}");

        a.dc.source = "V1".to_string();
        assert!(validate(&with_source(), &a).is_empty());
    }

    #[test]
    fn validation_checks_tran_and_ac_numbers() {
        let s = with_source();
        let mut a = Analyses::default();
        a.tran.step = "0".to_string();
        assert!(
            validate(&s, &a).iter().any(|e| e.contains("TRAN step")),
            "{:?}",
            validate(&s, &a)
        );

        let mut a = Analyses::default();
        a.tran.enabled = false;
        a.ac.enabled = true;
        a.ac.points = "0".to_string();
        a.ac.start = "x".to_string();
        let errors = validate(&s, &a);
        assert!(errors.iter().any(|e| e.contains("points")), "{errors:?}");
        assert!(
            errors.iter().any(|e| e.contains("start frequency")),
            "{errors:?}"
        );

        a.ac.points = "10".to_string();
        a.ac.start = "1meg".to_string();
        a.ac.stop = "1".to_string();
        let errors = validate(&s, &a);
        assert!(
            errors.iter().any(|e| e.contains("greater than")),
            "{errors:?}"
        );
    }
}
