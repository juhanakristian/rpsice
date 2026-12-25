//! Bundled models and drawn diode circuits against a real ngspice binary.
//! Skipped gracefully when ngspice is not installed.

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use rspice::analysis::AnalysisKind;
use rspice::models::{ModelKind, builtins};
use rspice::netlist::generate;
use rspice::schematic::{ComponentKind, Rotation, Schematic, SinParams, Waveform};
use rspice::sim::{RawFile, SimHandle, SimStatus};

fn ngspice_available() -> bool {
    Command::new("ngspice")
        .arg("-v")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn run(deck: &str) -> RawFile {
    let sim = SimHandle::new();
    sim.start(deck, "ngspice", || {});
    let deadline = Instant::now() + Duration::from_secs(30);
    while sim.is_running() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    let log = sim.log();
    assert_eq!(sim.status(), SimStatus::Done, "{deck}\n{log}");
    // ngspice only warns about parameters it doesn't know.
    assert!(
        !log.to_ascii_lowercase().contains("unrecognized"),
        "{deck}\n{log}"
    );
    sim.take_result().expect("a result").expect("a rawfile")
}

/// Operating-point voltage of node `out`.
fn op_out(circuit: &str) -> f64 {
    let raw = run(&format!(
        "* model test\n{circuit}\n.op\n.control\nset filetype=ascii\nrun\nwrite output.raw\n.endc\n.end\n"
    ));
    raw.real_series("v(out)").expect("v(out)")[0]
}

#[test]
fn bundled_models_behave_like_their_devices() {
    if !ngspice_available() {
        eprintln!("skipping bundled_models_behave_like_their_devices: ngspice not installed");
        return;
    }
    for model in builtins() {
        let (name, card) = (&model.name, &model.card);
        match model.kind {
            ModelKind::Diode => {
                let forward = op_out(&format!("V1 in 0 5\nR1 in out 1k\nD1 out 0 {name}\n{card}"));
                assert!((0.4..0.8).contains(&forward), "{name}: {forward}");
                let reverse = op_out(&format!("V1 in 0 5\nR1 in out 1k\nD1 0 out {name}\n{card}"));
                assert!(reverse > 4.9, "{name}: {reverse}");
            }
            ModelKind::Npn | ModelKind::Pnp => {
                // About 4 uA of base current; the collector load drops
                // beta * 4 uA * 1k.
                let v = if model.kind == ModelKind::Npn { 5 } else { -5 };
                let out = op_out(&format!(
                    "V1 in 0 {v}\nRB in b 1meg\nRC in out 1k\nQ1 out b 0 {name}\n{card}"
                ));
                let beta = (5.0 - out.abs()) / 1e3 / 4.3e-6;
                assert!((80.0..450.0).contains(&beta), "{name}: beta {beta}");
            }
            ModelKind::Nmos => {
                let switch = |gate: f64| {
                    op_out(&format!(
                        "V1 in 0 5\nVG g 0 {gate}\nRD in out 100\n\
                         M1 out g 0 0 {name} W=100u L=100u\n{card}"
                    ))
                };
                assert!(switch(0.0) > 4.9, "{name} should be off");
                let on = switch(10.0);
                assert!(on < 0.2, "{name} should be on: {on}");
            }
            ModelKind::Pmos => panic!("{name}: add a P-channel check"),
        }
    }
}

/// Half-wave rectifier: a 5 V sine through D1 into a load resistor.
fn rectifier(model: &str) -> Schematic {
    let mut s = Schematic::new();
    let v = s.add_component(ComponentKind::VoltageSource, (0, 0)); // (0,-3) (0,3)
    let d = s.add_component(ComponentKind::Diode, (5, -3)); // A (2,-3), K (8,-3)
    let r = s.add_component(ComponentKind::Resistor, (10, 0)); // (10,-3) (10,3)
    s.add_component(ComponentKind::Ground, (0, 3));
    s.component_mut(r).unwrap().rotation = Rotation::R90;
    s.component_mut(d).unwrap().model = model.to_string();
    s.component_mut(v).unwrap().waveform = Some(Waveform::Sin(SinParams {
        amplitude: "5".into(),
        ..Default::default()
    }));
    for (a, b) in [((0, -3), (2, -3)), ((8, -3), (10, -3)), ((10, 3), (0, 3))] {
        assert!(s.add_wire(a, b).is_some());
    }
    s.add_label("out", (9, -3));
    s
}

#[test]
fn drawn_rectifier_passes_only_the_positive_half() {
    if !ngspice_available() {
        eprintln!("skipping drawn_rectifier_passes_only_the_positive_half: ngspice not installed");
        return;
    }
    for model in ["1N4148", "1N4007"] {
        let netlist = generate(&rectifier(model));
        assert!(netlist.validation.is_clean(), "{:?}", netlist.validation);
        let raw = run(&netlist.run_deck(".tran 5u 2m"));
        let out = raw.real_series("v(out)").expect("v(out)");
        let max = out.iter().copied().fold(f64::MIN, f64::max);
        let min = out.iter().copied().fold(f64::MAX, f64::min);
        assert!((4.0..4.7).contains(&max), "{model}: max {max}");
        assert!(min > -0.1, "{model}: min {min}");
    }
}

/// The bundled example, run with its own analysis settings.
#[test]
fn bridge_rectifier_example_gives_smoothed_full_wave_dc() {
    if !ngspice_available() {
        eprintln!("skipping bridge_rectifier_example: ngspice not installed");
        return;
    }
    let project =
        rspice::project::from_json(include_str!("../examples/bridge_rectifier.json")).unwrap();
    let netlist = generate(&project.schematic);
    assert!(netlist.validation.is_clean(), "{:?}", netlist.validation);
    let raw = run(&netlist.run_deck(&AnalysisKind::Tran.spice_line(&project.analyses)));
    let time = raw.x_values();
    let out = raw.real_series("v(out)").expect("v(out)");

    // Skip the first cycle, then look at each half cycle separately: both
    // polarities of the input must recharge the capacitor.
    for half in 2..6 {
        let (from, to) = (half as f64 * 0.01, (half + 1) as f64 * 0.01);
        let window: Vec<f64> = time
            .iter()
            .zip(&out)
            .filter(|(t, _)| (from..to).contains(*t))
            .map(|(_, v)| *v)
            .collect();
        let max = window.iter().copied().fold(f64::MIN, f64::max);
        let min = window.iter().copied().fold(f64::MAX, f64::min);
        println!("half cycle {half}: {min:.2}..{max:.2} V");
        assert!((8.3..9.0).contains(&max), "half cycle {half}: max {max}");
        assert!(
            (7.5..max - 0.3).contains(&min),
            "half cycle {half}: min {min}"
        );
    }
}
