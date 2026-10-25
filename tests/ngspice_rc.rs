//! End-to-end test of the simulation spine against a real ngspice binary.
//! Skipped gracefully when ngspice is not installed.

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use rspice::analysis::{AcAnalysis, Analyses, AnalysisKind};
use rspice::netlist::generate;
use rspice::schematic::{ComponentKind, GridPos, Rotation, Schematic};
use rspice::sim::{SimHandle, SimStatus, rc_demo_deck};

fn ngspice_available() -> bool {
    Command::new("ngspice")
        .arg("-v")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

#[test]
fn rc_demo_runs_and_charges() {
    if !ngspice_available() {
        eprintln!("skipping rc_demo_runs_and_charges: ngspice not installed");
        return;
    }

    let sim = SimHandle::new();
    sim.start(&rc_demo_deck(), "ngspice", || {});

    let deadline = Instant::now() + Duration::from_secs(60);
    while sim.is_running() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(
        sim.status(),
        SimStatus::Done,
        "simulation did not finish cleanly; log:\n{}",
        sim.log()
    );

    let raw = sim
        .take_result()
        .expect("a result")
        .unwrap_or_else(|e| panic!("run failed: {e}"));
    assert_eq!(raw.plotname, "Transient Analysis");

    let t = raw.x_values();
    let vout = raw.real_series("v(out)").expect("v(out) in rawfile");
    assert_eq!(t.len(), vout.len());
    assert!(vout.len() > 100, "expected many time points");

    // RC charge: starts near 0, ends near the 1V supply. With `uic`,
    // ngspice's first point is one step in, so allow a small initial value.
    assert!(vout[0].abs() < 1e-3, "starts discharged, got {}", vout[0]);
    let last = *vout.last().unwrap();
    assert!((last - 1.0).abs() < 1e-3, "charges to ~1V, got {last}");

    // Roughly monotonic rise.
    let mid = vout[vout.len() / 2];
    assert!(vout[1] < mid && mid < last);
}

#[test]
fn missing_ngspice_gives_friendly_error() {
    let sim = SimHandle::new();
    sim.start(
        &rc_demo_deck(),
        "ngspice-definitely-missing-rspice-test",
        || {},
    );

    let deadline = Instant::now() + Duration::from_secs(10);
    while sim.is_running() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }

    assert_eq!(sim.status(), SimStatus::Failed);
    let log = sim.log();
    assert!(
        log.contains("not found") && log.contains("brew install ngspice"),
        "expected a friendly install hint, got:\n{log}"
    );
}

/// Drawn RC low-pass: V1 → R1 → node `net1` → C1 → ground.
fn rc_lowpass_schematic() -> Schematic {
    let mut s = Schematic::new();
    s.add_component(ComponentKind::VoltageSource, (0, 0));
    s.add_component(ComponentKind::Resistor, (10, -3));
    let c = s.add_component(ComponentKind::Capacitor, (13, 3));
    s.component_mut(c).unwrap().rotation = Rotation::R90;
    s.add_component(ComponentKind::Ground, (0, 3));

    let wires: [(GridPos, GridPos); 4] = [
        ((0, -3), (7, -3)),
        ((13, -3), (13, 0)),
        ((13, 6), (13, 8)),
        ((13, 8), (0, 8)),
    ];
    for (a, b) in wires {
        assert!(s.add_wire(a, b).is_some());
    }
    assert!(s.add_wire((0, 8), (0, 3)).is_some());
    s.add_label("in", (3, -3));
    s.add_label("out", (13, -1));
    s
}

fn wait_for(sim: &SimHandle) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while sim.is_running() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(
        sim.status(),
        SimStatus::Done,
        "simulation did not finish cleanly; log:\n{}",
        sim.log()
    );
}

fn run_analysis(
    schematic: &Schematic,
    analyses: &Analyses,
    kind: AnalysisKind,
) -> rspice::sim::RawFile {
    let netlist = generate(schematic);
    assert!(!netlist.validation.has_errors(), "{:?}", netlist.validation);
    let sim = SimHandle::new();
    sim.start(
        &netlist.run_deck(&kind.spice_line(analyses)),
        "ngspice",
        || {},
    );
    wait_for(&sim);
    sim.take_result()
        .expect("a result")
        .unwrap_or_else(|e| panic!("run failed: {e}"))
}

/// Draw an RC low-pass in the schematic model, compile it with the netlist
/// generator, and run that deck — the full draw → run → plot path.
#[test]
fn generated_schematic_netlist_runs_and_charges() {
    if !ngspice_available() {
        eprintln!("skipping generated_schematic_netlist_runs_and_charges: ngspice not installed");
        return;
    }

    let s = rc_lowpass_schematic();
    let netlist = generate(&s);
    assert!(!netlist.validation.has_errors(), "{:?}", netlist.validation);

    let analyses = Analyses::default();
    let deck = netlist.run_deck(&AnalysisKind::Tran.spice_line(&analyses));
    let sim = SimHandle::new();
    sim.start(&deck, "ngspice", || {});

    let deadline = Instant::now() + Duration::from_secs(60);
    while sim.is_running() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(
        sim.status(),
        SimStatus::Done,
        "simulation did not finish cleanly; log:\n{}",
        sim.log()
    );

    let raw = sim
        .take_result()
        .expect("a result")
        .unwrap_or_else(|e| panic!("run failed: {e}"));
    let vout = raw.real_series("v(out)").expect("v(out) in rawfile");
    assert!(vout.len() > 100);
    assert!(vout[0].abs() < 1e-3, "starts discharged, got {}", vout[0]);
    let last = *vout.last().unwrap();
    assert!((last - 1.0).abs() < 1e-3, "charges to ~1V, got {last}");
}

/// A generated deck with a deliberately shorted source must fail with a
/// readable message rather than a silent empty plot.
#[test]
fn shorted_source_failure_is_reported() {
    if !ngspice_available() {
        return;
    }

    let mut s = Schematic::new();
    let v = s.add_component(ComponentKind::VoltageSource, (0, 0));
    s.add_component(ComponentKind::Resistor, (0, -6));
    s.add_component(ComponentKind::Ground, (0, 3));
    // Wire the source's two pins together: node `in` is `0` on both ends.
    assert!(s.add_wire((0, -3), (0, -6)).is_some());
    assert!(s.add_wire((0, -6), (6, -6)).is_some());
    assert!(s.add_wire((6, -6), (6, 3)).is_some());
    assert!(s.add_wire((6, 3), (0, 3)).is_some());
    s.component_mut(v).unwrap().designator = "V1".to_string();

    let netlist = generate(&s);
    assert!(
        netlist.text.contains("V1 0 0 "),
        "expected a shorted source deck:\n{}",
        netlist.text
    );

    let analyses = Analyses::default();
    let deck = netlist.run_deck(&AnalysisKind::Tran.spice_line(&analyses));
    let sim = SimHandle::new();
    sim.start(&deck, "ngspice", || {});
    let deadline = Instant::now() + Duration::from_secs(60);
    while sim.is_running() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }

    assert_eq!(sim.status(), SimStatus::Failed, "log:\n{}", sim.log());
    let log = sim.log();
    assert!(log.contains("shorted VSRC"), "log:\n{log}");
}

#[test]
fn generated_rc_ac_sweep_shows_low_pass_roll_off() {
    if !ngspice_available() {
        return;
    }

    let schematic = rc_lowpass_schematic();
    let analyses = Analyses {
        ac: AcAnalysis {
            enabled: true,
            ..Default::default()
        },
        ..Default::default()
    };
    let raw = run_analysis(&schematic, &analyses, AnalysisKind::Ac);

    let freq = raw.x_values();
    assert!(
        freq.len() > 40,
        "expected a decade sweep, got {}",
        freq.len()
    );
    assert!(freq.first().unwrap() <= &1.0);
    assert!(freq.last().unwrap() >= &9.0e5);

    let mag = raw.magnitude_series("v(out)").expect("v(out) magnitude");
    assert!((mag[0] - 1.0).abs() < 1e-2, "passband ~1, got {}", mag[0]);
    let last = *mag.last().unwrap();
    assert!(last < 1e-3, "rolls off hard at 1 MHz, got {last}");
    // Magnitude falls monotonically across the sweep.
    assert!(mag[0] > mag[mag.len() / 2] && mag[mag.len() / 2] > last);

    let phase = raw.phase_series("v(out)").expect("phase");
    assert!(phase[0] > -20.0, "little phase shift low in the band");
    assert!(phase.last().unwrap() < &-80.0, "near -90° at 1 MHz");
}

#[test]
fn generated_rc_op_and_dc_sweep_run() {
    if !ngspice_available() {
        return;
    }

    let schematic = rc_lowpass_schematic();
    let op = Analyses {
        op: true,
        ..Default::default()
    };
    let raw = run_analysis(&schematic, &op, AnalysisKind::Op);
    assert_eq!(raw.plotname, "Operating Point");
    let voltage = raw.real_series("v(out)").expect("v(out)");
    assert!((voltage[0] - 1.0).abs() < 1e-9, "DC output follows source");

    let dc = Analyses {
        dc: rspice::analysis::DcAnalysis {
            enabled: true,
            source: "V1".to_string(),
            start: "0".to_string(),
            stop: "1".to_string(),
            step: "0.5".to_string(),
        },
        ..Default::default()
    };
    let raw = run_analysis(&schematic, &dc, AnalysisKind::Dc);
    let sweep = raw.x_values();
    let voltage = raw.real_series("v(out)").expect("v(out)");
    assert_eq!(sweep.len(), voltage.len());
    for (input, output) in sweep.iter().zip(&voltage) {
        assert!((input - output).abs() < 1e-9, "{input} → {output}");
    }
}

/// Every bundled example must load from its project file and simulate.
#[test]
fn bundled_examples_parse_and_simulate() {
    if !ngspice_available() {
        return;
    }
    let examples = [
        (
            "voltage divider",
            include_str!("../examples/voltage_divider.json"),
            false,
        ),
        (
            "rc low-pass",
            include_str!("../examples/rc_lowpass.json"),
            true,
        ),
        (
            "rlc resonator",
            include_str!("../examples/rlc_resonator.json"),
            true,
        ),
    ];
    for (name, json, has_ac) in examples {
        let project = rspice::project::from_json(json).unwrap_or_else(|e| panic!("{name}: {e}"));
        let schematic = project.schematic;
        let netlist = generate(&schematic);
        assert!(
            netlist.validation.is_clean(),
            "{name}: {:?}",
            netlist.validation
        );

        let transient = run_analysis(&schematic, &Analyses::default(), AnalysisKind::Tran);
        assert!(
            transient.num_points() > 10,
            "{name}: only {} transient points",
            transient.num_points()
        );
        assert!(
            transient.real_series("v(out)").is_some(),
            "{name}: labelled output net missing from the rawfile"
        );

        if has_ac {
            let analyses = Analyses {
                ac: AcAnalysis {
                    enabled: true,
                    ..Default::default()
                },
                ..Default::default()
            };
            let ac = run_analysis(&schematic, &analyses, AnalysisKind::Ac);
            assert!(
                ac.num_points() > 40,
                "{name}: only {} AC points",
                ac.num_points()
            );
        }
    }
}

/// The v0.1 acceptance path: load the RC example, run TRAN and AC, save the
/// project, reopen it, and run again.
#[test]
fn v0_1_acceptance_save_reload_rerun() {
    if !ngspice_available() {
        return;
    }
    let mut project =
        rspice::project::from_json(include_str!("../examples/rc_lowpass.json")).expect("example");
    project.analyses = Analyses {
        ac: AcAnalysis {
            enabled: true,
            ..Default::default()
        },
        ..Default::default()
    };

    let transient = run_analysis(&project.schematic, &project.analyses, AnalysisKind::Tran);
    let ac = run_analysis(&project.schematic, &project.analyses, AnalysisKind::Ac);
    assert!(transient.real_series("v(out)").is_some());
    let magnitude = ac.magnitude_series("v(out)").expect("AC magnitude");
    assert!(*magnitude.last().unwrap() < *magnitude.first().unwrap());

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("rc.json");
    rspice::project::save(&path, &project).expect("save");
    project = rspice::project::load(&path).expect("reload");
    assert!(
        project.analyses.ac.enabled,
        "analyses survive the round trip"
    );

    let rerun = run_analysis(&project.schematic, &project.analyses, AnalysisKind::Tran);
    assert_eq!(transient.num_points(), rerun.num_points());
}
