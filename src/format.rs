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

/// Grid lines for a log10-frequency axis: one per decade, plus 2 to 9 times
/// each decade, which only become visible when zoomed in.
pub fn decade_grid(bounds: (f64, f64)) -> Vec<egui_plot::GridMark> {
    let (first, last) = (bounds.0.floor(), bounds.1.ceil());
    if !(0.0..=100.0).contains(&(last - first)) {
        return Vec::new();
    }
    (first as i32..=last as i32)
        .flat_map(|decade| {
            (1..=9).map(move |multiple| egui_plot::GridMark {
                value: f64::from(decade) + f64::from(multiple).log10(),
                step_size: if multiple == 1 { 1.0 } else { 0.05 },
            })
        })
        // Labels of marks outside the plot would be drawn next to it.
        .filter(|mark| (bounds.0..=bounds.1).contains(&mark.value))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decade_grid_marks_every_decade() {
        let marks = decade_grid((-0.5, 2.5));
        let decades: Vec<f64> = marks
            .iter()
            .filter(|m| m.step_size == 1.0)
            .map(|m| m.value)
            .collect();
        assert_eq!(decades, [0.0, 1.0, 2.0]);
        assert!(marks.iter().any(|m| freq(m.value) == "200Hz"));
        assert!(decade_grid((-1e9, 1e9)).is_empty());
        assert!(decade_grid((f64::NAN, 1.0)).is_empty());
    }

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
