//! Number formatting shared by the editor overlays and result panels.

/// Engineering-suffixed label with about three significant figures.
pub fn si(value: f64) -> String {
    if value == 0.0 {
        return "0".to_string();
    }
    let abs = value.abs();
    let (divisor, suffix) = if abs >= 1e9 {
        (1e9, "G")
    } else if abs >= 1e6 {
        (1e6, "M")
    } else if abs >= 1e3 {
        (1e3, "k")
    } else if abs >= 1.0 {
        (1.0, "")
    } else if abs >= 1e-3 {
        (1e-3, "m")
    } else if abs >= 1e-6 {
        (1e-6, "µ")
    } else if abs >= 1e-9 {
        (1e-9, "n")
    } else {
        (1e-12, "p")
    };
    let scaled = value / divisor;
    if (scaled - scaled.round()).abs() < 5e-4 {
        format!("{}{suffix}", scaled.round())
    } else {
        format!("{scaled:.3}{suffix}")
    }
}

/// Engineering-suffixed frequency for a log10-frequency axis value.
pub fn freq(exponent: f64) -> String {
    let f = 10f64.powf(exponent);
    if f >= 1.0 {
        format!("{}Hz", si(f))
    } else {
        format!("{f:.3}Hz")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_engineering_prefixes() {
        assert_eq!(si(0.0), "0");
        assert_eq!(si(1.0), "1");
        assert_eq!(si(1.5), "1.500");
        assert_eq!(si(1_000.0), "1k");
        assert_eq!(si(1_234.0), "1.234k");
        assert_eq!(si(0.001), "1m");
        assert_eq!(si(0.000_001), "1µ");
        assert_eq!(si(-0.000_000_001), "-1n");
        assert_eq!(si(2.5e6), "2.500M");
    }

    #[test]
    fn formats_log_frequency() {
        assert_eq!(freq(0.0), "1Hz");
        assert_eq!(freq(3.0), "1kHz");
        assert_eq!(freq(6.0), "1MHz");
        assert_eq!(freq(2.0), "100Hz");
        assert_eq!(freq(-1.0), "0.100Hz");
    }
}
