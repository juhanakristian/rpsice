//! Parsing of ngspice ASCII rawfiles.
//!
//! A rawfile has a text header (`Title:`, `Plotname:`, `Flags:`,
//! `No. Variables:`, `No. Points:`), a `Variables:` section naming each
//! variable, and a `Values:` section with the data point-major: each record
//! starts with `<point-index> <value-of-var-0>` on one line followed by one
//! line per remaining variable. Complex values (AC analysis) are written as
//! `real,imag`. Binary rawfiles are rejected; the runner forces ASCII via
//! `set filetype=ascii`.

use std::collections::HashMap;

use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ParseError {
    #[error("missing header field: {0}")]
    MissingField(&'static str),
    #[error("unexpected end of file in section: {0}")]
    UnexpectedEof(&'static str),
    #[error("malformed line: {0:?}")]
    Malformed(String),
    #[error("invalid number: {0:?}")]
    InvalidNumber(String),
    #[error("binary rawfiles are not supported")]
    BinaryUnsupported,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Value {
    Real(f64),
    Complex(f64, f64),
}

impl Value {
    pub fn real(self) -> f64 {
        match self {
            Value::Real(v) => v,
            Value::Complex(re, _) => re,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawVariable {
    pub name: String,
    pub kind: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RawFile {
    pub title: String,
    pub plotname: String,
    pub variables: Vec<RawVariable>,
    /// Column-major data: `data[var_index][point_index]`.
    pub data: Vec<Vec<Value>>,
}

impl RawFile {
    pub fn parse(text: &str) -> Result<Self, ParseError> {
        let mut lines = text.lines();

        // Header
        let mut title = None;
        let mut plotname = None;
        let mut nvars: Option<usize> = None;
        let mut npoints: Option<usize> = None;
        for line in lines.by_ref() {
            let line = line.trim_end();
            if line == "Variables:" {
                break;
            }
            if let Some(v) = line.strip_prefix("Title:") {
                title = Some(v.trim().to_string());
            } else if let Some(v) = line.strip_prefix("Plotname:") {
                plotname = Some(v.trim().to_string());
            } else if let Some(v) = line.strip_prefix("No. Variables:") {
                nvars = Some(
                    v.trim()
                        .parse()
                        .map_err(|_| ParseError::InvalidNumber(v.trim().to_string()))?,
                );
            } else if let Some(v) = line.strip_prefix("No. Points:") {
                npoints = Some(
                    v.trim()
                        .parse()
                        .map_err(|_| ParseError::InvalidNumber(v.trim().to_string()))?,
                );
            }
            // Other header lines (Date:, Flags:, Command:, ...) are ignored.
        }
        let nvars = nvars.ok_or(ParseError::MissingField("No. Variables"))?;
        let npoints = npoints.ok_or(ParseError::MissingField("No. Points"))?;
        let title = title.ok_or(ParseError::MissingField("Title"))?;
        let plotname = plotname.ok_or(ParseError::MissingField("Plotname"))?;

        // Variables section
        let mut variables = Vec::with_capacity(nvars);
        for _ in 0..nvars {
            let line = lines.next().ok_or(ParseError::UnexpectedEof("variables"))?;
            let mut it = line.split_whitespace();
            let _index = it
                .next()
                .ok_or_else(|| ParseError::Malformed(line.to_string()))?;
            let name = it
                .next()
                .ok_or_else(|| ParseError::Malformed(line.to_string()))?
                .to_string();
            let kind = it.next().unwrap_or_default().to_string();
            variables.push(RawVariable { name, kind });
        }

        // Values section
        let section = lines.next().ok_or(ParseError::UnexpectedEof("values"))?;
        match section.trim() {
            "Values:" => {}
            "Binary:" => return Err(ParseError::BinaryUnsupported),
            other => return Err(ParseError::Malformed(other.to_string())),
        }

        let mut data: Vec<Vec<Value>> = vec![Vec::with_capacity(npoints); nvars];
        for _ in 0..npoints {
            // First line of a record: "<point-index> <value-of-var-0>".
            // ngspice separates records with blank lines; skip them.
            let first = lines
                .by_ref()
                .find(|l| !l.trim().is_empty())
                .ok_or(ParseError::UnexpectedEof("values"))?;
            let mut it = first.split_whitespace();
            let _point_index = it
                .next()
                .ok_or_else(|| ParseError::Malformed(first.to_string()))?;
            let tok = it
                .next()
                .ok_or_else(|| ParseError::Malformed(first.to_string()))?;
            data[0].push(parse_value(tok)?);
            for var in data.iter_mut().take(nvars).skip(1) {
                let line = lines.next().ok_or(ParseError::UnexpectedEof("values"))?;
                let tok = line
                    .split_whitespace()
                    .next()
                    .ok_or_else(|| ParseError::Malformed(line.to_string()))?;
                var.push(parse_value(tok)?);
            }
        }

        Ok(RawFile {
            title,
            plotname,
            variables,
            data,
        })
    }

    /// Leave out the nodes and currents inside subcircuits, such as
    /// `v(xu1.x)`. Names from the schematic never contain a dot.
    pub fn without_subcircuit_internals(mut self) -> Self {
        let keep: Vec<bool> = self
            .variables
            .iter()
            .map(|v| !v.name.contains('.'))
            .collect();
        let mut kept = keep.iter();
        self.variables.retain(|_| *kept.next().unwrap());
        let mut kept = keep.iter();
        self.data.retain(|_| *kept.next().unwrap());
        self
    }

    /// Values of variable 0 (time / frequency / sweep), real parts.
    pub fn x_values(&self) -> Vec<f64> {
        self.data
            .first()
            .map(|col| col.iter().map(|v| v.real()).collect())
            .unwrap_or_default()
    }

    /// Real parts of the named variable's series, one entry per point.
    pub fn real_series(&self, name: &str) -> Option<Vec<f64>> {
        let idx = self.variables.iter().position(|v| v.name == name)?;
        Some(self.data[idx].iter().map(|v| v.real()).collect())
    }

    /// Imaginary parts of the named variable's series (zero for real
    /// plots).
    pub fn imag_series(&self, name: &str) -> Option<Vec<f64>> {
        let idx = self.variables.iter().position(|v| v.name == name)?;
        Some(
            self.data[idx]
                .iter()
                .map(|v| match v {
                    Value::Real(_) => 0.0,
                    Value::Complex(_, im) => *im,
                })
                .collect(),
        )
    }

    /// Magnitude of the named series (AC output).
    pub fn magnitude_series(&self, name: &str) -> Option<Vec<f64>> {
        let idx = self.variables.iter().position(|v| v.name == name)?;
        Some(
            self.data[idx]
                .iter()
                .map(|v| match v {
                    Value::Real(re) => re.abs(),
                    Value::Complex(re, im) => (re * re + im * im).sqrt(),
                })
                .collect(),
        )
    }

    /// Phase of the named series in degrees (AC output).
    pub fn phase_series(&self, name: &str) -> Option<Vec<f64>> {
        let idx = self.variables.iter().position(|v| v.name == name)?;
        Some(
            self.data[idx]
                .iter()
                .map(|v| match v {
                    Value::Real(re) => {
                        if *re < 0.0 {
                            180.0
                        } else {
                            0.0
                        }
                    }
                    Value::Complex(re, im) => im.atan2(*re).to_degrees(),
                })
                .collect(),
        )
    }

    /// Number of data points per variable.
    pub fn num_points(&self) -> usize {
        self.data.first().map_or(0, Vec::len)
    }

    /// First-point values of node-voltage variables, keyed by lowercased
    /// node name (`v(out)` → `out`). Intended for operating-point files.
    pub fn node_voltages(&self) -> HashMap<String, f64> {
        let mut voltages = HashMap::new();
        for (i, variable) in self.variables.iter().enumerate() {
            let name = variable.name.to_ascii_lowercase();
            if let Some(node) = name
                .strip_prefix("v(")
                .and_then(|rest| rest.strip_suffix(')'))
                && let Some(value) = self.data[i].first()
            {
                voltages.insert(node.to_string(), value.real());
            }
        }
        voltages
    }

    /// First-point values of source branch currents, keyed by lowercased
    /// designator (`i(v1)` or `v1#branch` → `v1`).
    pub fn branch_currents(&self) -> HashMap<String, f64> {
        let mut currents = HashMap::new();
        for (i, variable) in self.variables.iter().enumerate() {
            let name = variable.name.to_ascii_lowercase();
            let designator = name
                .strip_prefix("i(")
                .and_then(|rest| rest.strip_suffix(')'))
                .or_else(|| name.strip_suffix("#branch"));
            if let Some(designator) = designator
                && let Some(value) = self.data[i].first()
            {
                currents.insert(designator.to_string(), value.real());
            }
        }
        currents
    }
}

fn parse_value(tok: &str) -> Result<Value, ParseError> {
    if let Some((re, im)) = tok.split_once(',') {
        let re = re
            .parse()
            .map_err(|_| ParseError::InvalidNumber(tok.to_string()))?;
        let im = im
            .parse()
            .map_err(|_| ParseError::InvalidNumber(tok.to_string()))?;
        Ok(Value::Complex(re, im))
    } else {
        tok.parse()
            .map(Value::Real)
            .map_err(|_| ParseError::InvalidNumber(tok.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Golden samples mirror byte-for-byte what ngspice-47 writes:
    // leading space before the point index, blank line between records,
    // complex files write every value as `re,im`.
    const TRAN_SAMPLE: &str = "\
Title: * rspice rc demo
Date: Sun Oct 18 11:58:11  2026
Command: ngspice-47, Build
Plotname: Transient Analysis
Flags: real
No. Variables: 4
No. Points: 3
Variables:
	0	time	time
	1	v(in)	voltage
	2	v(out)	voltage
	3	i(v1)	current
Values:
 0	1.000000000000000e-08
	1.000000000000000e+00
	9.999900000999989e-06
	-9.999900000999991e-04

 1	2.000000000000000e-08
	1.000000000000000e+00
	1.999970000399995e-05
	-9.999800002999961e-04

 2	4.000000000000000e-08
	1.000000000000000e+00
	3.999910001599974e-05
	-9.999600008999841e-04
";

    const AC_SAMPLE: &str = "\
Title: * rc ac
Date: Sun Oct 18 11:58:26  2026
Command: ngspice-47, Build
Plotname: AC Analysis
Flags: complex
No. Variables: 3
No. Points: 2
Variables:
	0	frequency	frequency grid=3
	1	v(in)	voltage
	2	v(out)	voltage
Values:
 0	1.000000000000000e+00,0.000000000000000e+00
	1.000000000000000e+00,0.000000000000000e+00
	9.999605231408795e-01,-6.282937266758386e-03

 1	2.154434690031884e+00,0.000000000000000e+00
	1.000000000000000e+00,0.000000000000000e+00
	9.998167909893710e-01,-1.353423234200225e-02
";

    #[test]
    fn parses_transient_rawfile() {
        let raw = RawFile::parse(TRAN_SAMPLE).unwrap();
        assert_eq!(raw.title, "* rspice rc demo");
        assert_eq!(raw.plotname, "Transient Analysis");
        assert_eq!(raw.variables.len(), 4);
        assert_eq!(raw.variables[0].name, "time");
        assert_eq!(raw.variables[2].kind, "voltage");
        assert_eq!(raw.variables[3].kind, "current");
        assert_eq!(raw.num_points(), 3);
        assert_eq!(raw.x_values(), vec![1e-8, 2e-8, 4e-8]);
        let vout = raw.real_series("v(out)").unwrap();
        assert!((vout[2] - 3.999910001599974e-05).abs() < 1e-18);
        assert!((raw.real_series("i(v1)").unwrap()[0] - -9.99990000099999e-04).abs() < 1e-18);
        assert_eq!(raw.real_series("v(nope)"), None);
    }

    #[test]
    fn parses_ac_rawfile_with_complex_values() {
        let raw = RawFile::parse(AC_SAMPLE).unwrap();
        assert_eq!(raw.plotname, "AC Analysis");
        assert_eq!(raw.num_points(), 2);
        // The `grid=3` suffix on the frequency variable's kind is ignored.
        assert_eq!(raw.variables[0].kind, "frequency");
        // Even the axis is written as `re,im` in complex files.
        assert_eq!(raw.x_values(), vec![1.0, 2.154434690031884]);
        // Complex value preserved: real part available via real_series.
        match raw.data[2][1] {
            Value::Complex(re, im) => {
                assert!((re - 9.99816790989371e-01).abs() < 1e-15);
                assert!((im - -1.353423234200225e-02).abs() < 1e-16);
            }
            Value::Real(v) => panic!("expected complex, got {v}"),
        }
        assert!((raw.real_series("v(out)").unwrap()[0] - 9.999605231408795e-01).abs() < 1e-15);
    }

    #[test]
    fn derives_ac_magnitude_and_phase() {
        let raw = RawFile::parse(AC_SAMPLE).unwrap();
        let mag = raw.magnitude_series("v(out)").unwrap();
        assert!((mag[0] - 1.0).abs() < 1e-4, "{}", mag[0]);
        let phase = raw.phase_series("v(out)").unwrap();
        // Slight lag: imag is negative.
        assert!(phase[0] < 0.0 && phase[0] > -1.0);
        assert_eq!(
            raw.imag_series("v(out)").unwrap()[0],
            -6.282937266758386e-03
        );
    }

    const OP_SAMPLE: &str = "\
Title: * divider op
Date: Sun Oct 18 23:15:10  2026
Command: ngspice-47, Build
Plotname: Operating Point
Flags: real
No. Variables: 3
No. Points: 1
Variables:
\t0\tv(in)\tvoltage
\t1\tv(out)\tvoltage
\t2\ti(v1)\tcurrent
Values:
 0\t1.000000000000000e+00
\t5.000000000000000e-01
\t-5.000000000000000e-04
";

    #[test]
    fn parses_operating_point_rawfile() {
        let raw = RawFile::parse(OP_SAMPLE).unwrap();
        assert_eq!(raw.plotname, "Operating Point");
        assert_eq!(raw.num_points(), 1);
        assert_eq!(raw.variables[0].name, "v(in)");
        assert_eq!(raw.variables[2].kind, "current");
        assert_eq!(raw.real_series("v(out)").unwrap(), vec![0.5]);
        assert_eq!(raw.real_series("i(v1)").unwrap(), vec![-5e-4]);
    }

    #[test]
    fn operating_point_maps_nodes_and_branch_currents() {
        let raw = RawFile::parse(OP_SAMPLE).unwrap();
        let voltages = raw.node_voltages();
        assert_eq!(voltages.get("in"), Some(&1.0));
        assert_eq!(voltages.get("out"), Some(&0.5));
        assert_eq!(voltages.get("v1"), None, "not a node name");

        let currents = raw.branch_currents();
        assert_eq!(currents.get("v1"), Some(&-5e-4));
    }

    #[test]
    fn branch_current_names_with_hash_suffix_are_mapped() {
        let text = OP_SAMPLE.replace("\ti(v1)\tcurrent", "\tv1#branch\tcurrent");
        let raw = RawFile::parse(&text).unwrap();
        assert_eq!(raw.branch_currents().get("v1"), Some(&-5e-4));
    }

    #[test]
    fn rejects_binary_rawfile() {
        let text = TRAN_SAMPLE.replace("Values:", "Binary:");
        assert_eq!(RawFile::parse(&text), Err(ParseError::BinaryUnsupported));
    }

    #[test]
    fn rejects_truncated_values() {
        let truncated = &TRAN_SAMPLE[..TRAN_SAMPLE.len() - 30];
        assert!(matches!(
            RawFile::parse(truncated),
            Err(ParseError::UnexpectedEof(_)) | Err(ParseError::InvalidNumber(_))
        ));
    }
}
