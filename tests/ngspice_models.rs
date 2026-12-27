//! Bundled models and drawn diode circuits against a real ngspice binary.
//! Skipped gracefully when ngspice is not installed.

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use rspice::analysis::AnalysisKind;
use rspice::models::{ModelKind, ModelStore, builtins};
use rspice::netlist::{generate, generate_with};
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
            ModelKind::Nmos | ModelKind::Pmos => {
                let sign = if model.kind == ModelKind::Nmos { 1 } else { -1 };
                let switch = |gate: i32| {
                    op_out(&format!(
                        "V1 in 0 {}\nVG g 0 {}\nRD in out 100\n\
                         M1 out g 0 0 {name} W=100u L=100u M=1\n{card}",
                        5 * sign,
                        gate * sign
                    ))
                    .abs()
                };
                assert!(switch(0) > 4.9, "{name} should be off");
                let on = switch(10);
                assert!(on < 0.2, "{name} should be on: {on}");
            }
            ModelKind::OpAmp => {
                // A follower on a single supply.
                let out = op_out(&format!(
                    "V1 in 0 2\nV2 vcc 0 12\nXU1 in out vcc 0 out {name}\nR1 out 0 10k\n{card}"
                ));
                assert!((out - 2.0).abs() < 0.01, "{name}: {out}");
            }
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

/// Run a bundled example with its own settings for `kind`.
fn run_example(json: &str, kind: AnalysisKind) -> RawFile {
    let project = rspice::project::from_json(json).unwrap();
    assert!(project.analyses.enabled().contains(&kind));
    let netlist = generate(&project.schematic);
    assert!(netlist.validation.is_clean(), "{:?}", netlist.validation);
    run(&netlist.run_deck(&kind.spice_line(&project.analyses)))
}

/// The bundled example, run with its own analysis settings.
#[test]
fn bridge_rectifier_example_gives_smoothed_full_wave_dc() {
    if !ngspice_available() {
        eprintln!("skipping bridge_rectifier_example: ngspice not installed");
        return;
    }
    let raw = run_example(
        include_str!("../examples/bridge_rectifier.json"),
        AnalysisKind::Tran,
    );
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

#[test]
fn common_emitter_example_amplifies() {
    if !ngspice_available() {
        eprintln!("skipping common_emitter_example: ngspice not installed");
        return;
    }
    let json = include_str!("../examples/common_emitter.json");

    let op = run_example(json, AnalysisKind::Op).node_voltages();
    println!("op: {op:?}");
    // Biased in the active region: the collector sits mid-supply.
    assert!(
        op.values().any(|v| (4.0..8.0).contains(v)),
        "no mid-supply collector: {op:?}"
    );

    let ac = run_example(json, AnalysisKind::Ac);
    let freq = ac.x_values();
    let gain = ac.magnitude_series("v(out)").expect("v(out)");
    let at = |f: f64| gain[freq.iter().position(|&x| x >= f * 0.99).unwrap()];
    println!("gain: {} {} {}", at(1.0), at(1e4), at(1e8));
    assert!((100.0..250.0).contains(&at(1e4)), "midband {}", at(1e4));
    assert!(at(1.0) < at(1e4) / 2.0 && at(1e8) < at(1e4) / 2.0);

    let tran = run_example(json, AnalysisKind::Tran);
    let out = tran.real_series("v(out)").expect("v(out)");
    let input = tran.real_series("v(in)").expect("v(in)");
    let max = out.iter().copied().fold(f64::MIN, f64::max);
    let min = out.iter().copied().fold(f64::MAX, f64::min);
    println!("tran: {min}..{max}");
    assert!(max > 0.4 && min < -0.4, "{min}..{max}");
    // Inverting: output and input swing in opposite directions.
    let correlation: f64 = input.iter().zip(&out).map(|(a, b)| a * b).sum();
    assert!(correlation < 0.0);
}

#[test]
fn mosfet_switch_example_toggles() {
    if !ngspice_available() {
        eprintln!("skipping mosfet_switch_example: ngspice not installed");
        return;
    }
    let raw = run_example(
        include_str!("../examples/mosfet_switch.json"),
        AnalysisKind::Tran,
    );
    let time = raw.x_values();
    let gate = raw.real_series("v(gate)").expect("v(gate)");
    let out = raw.real_series("v(out)").expect("v(out)");
    let at = |series: &[f64], t: f64| series[time.iter().position(|&x| x >= t).unwrap()];
    for cycle in 0..3 {
        // Gate high from 0.1 ms to 0.6 ms of each 1 ms period.
        let (on, off) = (cycle as f64 * 1e-3 + 4e-4, cycle as f64 * 1e-3 + 9e-4);
        assert!(at(&gate, on) > 4.9 && at(&out, on) < 0.2, "cycle {cycle}");
        assert!(
            at(&gate, off) < 0.1 && at(&out, off) > 11.9,
            "cycle {cycle}"
        );
    }
}

/// Custom cards survive a save and reload, and simulate, including a VDMOS
/// part of the kind manufacturers publish.
#[test]
fn custom_models_simulate_after_reload() {
    if !ngspice_available() {
        eprintln!("skipping custom_models_simulate_after_reload: ngspice not installed");
        return;
    }
    let peak = |models: &ModelStore, schematic: &Schematic| {
        let netlist = generate_with(schematic, models, "");
        assert!(netlist.validation.is_clean(), "{:?}", netlist.validation);
        let raw = run(&netlist.run_deck(".tran 5u 2m"));
        let out = raw.real_series("v(out)").expect("v(out)");
        out.iter().copied().fold(f64::MIN, f64::max)
    };
    let mut project = rspice::project::Project {
        schematic: rectifier("RedLed"),
        ..Default::default()
    };
    project
        .models
        .save(None, ".model RedLed D(IS=1e-20 N=1.7\n+ RS=2)")
        .unwrap();
    let project = rspice::project::from_json(&rspice::project::to_json(&project)).unwrap();
    // An LED drops far more than a silicon diode's 0.7 V.
    let led = peak(&project.models, &project.schematic);
    assert!((3.0..3.6).contains(&led), "{led}");

    let mut switch =
        rspice::project::from_json(include_str!("../examples/mosfet_switch.json")).unwrap();
    switch
        .models
        .save(None, ".model Power VDMOS(Vto=3 Kp=20 Rd=20m Rs=10m Cgs=1n)")
        .unwrap();
    let fet = switch
        .schematic
        .components()
        .iter()
        .find(|c| c.kind == ComponentKind::Nmos)
        .unwrap()
        .id;
    switch.schematic.component_mut(fet).unwrap().model = "Power".into();
    let netlist = generate_with(&switch.schematic, &switch.models, "");
    let raw = run(&netlist.run_deck(".tran 1u 1m"));
    let out = raw.real_series("v(out)").expect("v(out)");
    let min = out.iter().copied().fold(f64::MAX, f64::min);
    assert!(min < 0.1, "{min}");
}

#[test]
fn directives_change_the_simulation() {
    if !ngspice_available() {
        eprintln!("skipping directives_change_the_simulation: ngspice not installed");
        return;
    }
    let peak = |directives: &str| {
        let netlist = generate_with(&rectifier("1N4148"), &ModelStore::default(), directives);
        assert!(netlist.validation.is_clean(), "{:?}", netlist.validation);
        let raw = run(&netlist.run_deck(".tran 5u 2m"));
        let out = raw.real_series("v(out)").expect("v(out)");
        out.iter().copied().fold(f64::MIN, f64::max)
    };
    // A hot diode drops less voltage.
    let (cold, hot) = (peak(""), peak("* hot\n\n.options reltol=1e-4\n.temp 125\n"));
    assert!(hot > cold + 0.05, "{cold} {hot}");
}

#[test]
fn inverting_amplifier_example_has_a_gain_of_minus_ten() {
    if !ngspice_available() {
        eprintln!("skipping inverting_amplifier_example: ngspice not installed");
        return;
    }
    let raw = run_example(
        include_str!("../examples/inverting_amplifier.json"),
        AnalysisKind::Tran,
    );
    let input = raw.real_series("v(in)").expect("v(in)");
    let out = raw.real_series("v(out)").expect("v(out)");
    assert!(out.iter().copied().fold(f64::MIN, f64::max) > 0.99);
    for (i, o) in input.iter().zip(&out) {
        assert!((o + 10.0 * i).abs() < 1e-3, "{i} -> {o}");
    }
}

/// The same amplifier overdriven: the output stops at the op-amp's limits.
#[test]
fn op_amp_output_clips_at_its_limits() {
    if !ngspice_available() {
        eprintln!("skipping op_amp_output_clips_at_its_limits: ngspice not installed");
        return;
    }
    let mut project =
        rspice::project::from_json(include_str!("../examples/inverting_amplifier.json")).unwrap();
    let id = |kind| {
        let mut parts = project.schematic.components().iter();
        parts.find(|c| c.kind == kind).unwrap().id
    };
    let (source, op_amp) = (id(ComponentKind::VoltageSource), id(ComponentKind::OpAmp));
    project.schematic.component_mut(source).unwrap().waveform = Some(Waveform::Sin(SinParams {
        amplitude: "2".into(),
        ..Default::default()
    }));
    for (low, high) in [(-12.0, 12.0), (0.0, 5.0)] {
        let u = project.schematic.component_mut(op_amp).unwrap();
        (u.output_min, u.output_max) = (low.to_string(), high.to_string());
        let netlist = generate(&project.schematic);
        assert!(netlist.validation.is_clean(), "{:?}", netlist.validation);
        let raw = run(&netlist.run_deck(".tran 5u 3m"));
        let out = raw.real_series("v(out)").expect("v(out)");
        let max = out.iter().copied().fold(f64::MIN, f64::max);
        let min = out.iter().copied().fold(f64::MAX, f64::min);
        assert!((max - high).abs() < 0.01, "{low}..{high}: max {max}");
        assert!((min - low).abs() < 0.01, "{low}..{high}: min {min}");
    }

    // Within the limits the small-signal gain is unaffected.
    let u = project.schematic.component_mut(op_amp).unwrap();
    (u.output_min, u.output_max) = ("-12".into(), "12".into());
    let raw = run(&generate(&project.schematic).run_deck(".ac dec 5 10 1k"));
    let gain = raw.magnitude_series("v(out)").expect("v(out)");
    assert!(gain.iter().all(|g| (g - 10.0).abs() < 0.01), "{gain:?}");
}

fn range(series: &[f64]) -> (f64, f64) {
    let max = series.iter().copied().fold(f64::MIN, f64::max);
    (series.iter().copied().fold(f64::MAX, f64::min), max)
}

/// The LM358 example with another op-amp model and input sine.
fn lm358_example(store: &ModelStore, model: &str, amplitude: &str) -> Vec<f64> {
    let mut project =
        rspice::project::from_json(include_str!("../examples/lm358_amplifier.json")).unwrap();
    let ids: Vec<_> = project
        .schematic
        .components()
        .iter()
        .map(|c| c.id)
        .collect();
    for id in ids {
        let c = project.schematic.component_mut(id).unwrap();
        if c.kind == ComponentKind::OpAmp {
            c.model = model.into();
        }
        if let Some(Waveform::Sin(sin)) = &mut c.waveform {
            sin.amplitude = amplitude.into();
        }
    }
    let netlist = generate_with(&project.schematic, store, "");
    assert!(netlist.validation.is_clean(), "{:?}", netlist.validation);
    let raw = run(&netlist.run_deck(&AnalysisKind::Tran.spice_line(&project.analyses)));
    // Only signals of the schematic are left.
    assert!(raw.variables.iter().all(|v| !v.name.contains('.')));
    assert_eq!(raw.variables.len(), raw.data.len());
    raw.real_series("v(out)").expect("v(out)")
}

#[test]
fn lm358_amplifies_by_three_and_clips_at_its_supply() {
    if !ngspice_available() {
        eprintln!("skipping lm358_amplifies_by_three: ngspice not installed");
        return;
    }
    let store = ModelStore::default();
    let (min, max) = range(&lm358_example(&store, "LM358", "500m"));
    assert!(
        (min - 1.5).abs() < 0.02 && (max - 4.5).abs() < 0.02,
        "{min}..{max}"
    );
    let (min, max) = range(&lm358_example(&store, "LM358", "5"));
    assert!((-0.01..0.1).contains(&min), "{min}");
    assert!((10.0..11.0).contains(&max), "{max}");
}

/// The circuit topology most manufacturers' op-amp models use.
const BOYLE: &str = "\
* generic Boyle macromodel, textbook topology
.SUBCKT BOYLE 1 2 3 4 5
  C1   11 12 5.544E-12
  C2    6  7 20.00E-12
  DC    5 53 DX
  DE   54  5 DX
  DLP  90 91 DX
  DLN  92 90 DX
  DP    4  3 DX
  EGND 99  0 POLY(2) (3,0) (4,0) 0 .5 .5
  FB    7 99 POLY(5) VB VC VE VLP VLN 0 15.91E6 -20E6 20E6 20E6 -20E6
  GA    6  0 11 12 125.7E-6
  GCM   0  6 10 99 7.067E-9
  IEE   3 10 DC 10.04E-6
  HLIM 90  0 VLIM 1K
  Q1   11  2 13 QX
  Q2   12  1 14 QX
  R2    6  9 100.0E3
  RC1   4 11 7.957E3
  RC2   4 12 7.957E3
  RE1  13 10 2.773E3
  RE2  14 10 2.773E3
  REE  10 99 19.92E6
  RO1   8  5 50
  RO2   7 99 50
  RP    3  4 30.31E3
  VB    9  0 DC 0
  VC    3 53 DC 2.100
  VE   54  4 DC .6
  VLIM  7  8 DC 0
  VLP  91  0 DC 40
  VLN   0 92 DC 40
.MODEL DX D(IS=800.0E-18)
.MODEL QX PNP(IS=800.0E-18 BF=250)
.ENDS
";

#[test]
fn pasted_manufacturer_style_op_amp_works() {
    if !ngspice_available() {
        eprintln!("skipping pasted_manufacturer_style_op_amp: ngspice not installed");
        return;
    }
    let mut store = ModelStore::default();
    let name = store.save(None, BOYLE).unwrap();
    let (min, max) = range(&lm358_example(&store, &name, "500m"));
    assert!(
        (min - 1.5).abs() < 0.02 && (max - 4.5).abs() < 0.02,
        "{min}..{max}"
    );

    // The same block with its pins listed in another order.
    let card = BOYLE.replace(".SUBCKT BOYLE 1 2 3 4 5", ".SUBCKT OTHER 5 4 1 3 2");
    let card = format!("* rspice pins: out V- in+ V+ in-\n{card}");
    store.save(None, &card).unwrap();
    let (min, max) = range(&lm358_example(&store, "OTHER", "500m"));
    assert!(
        (min - 1.5).abs() < 0.02 && (max - 4.5).abs() < 0.02,
        "{min}..{max}"
    );
}

/// AC gain of a bundled example at `freq`, from the nearest point.
fn gain_at(raw: &RawFile, freq: f64) -> f64 {
    let gain = raw.magnitude_series("v(out)").expect("v(out)");
    let points = raw.x_values().into_iter().zip(gain);
    let distance = |f: f64| (f / freq).ln().abs();
    points
        .min_by(|a, b| distance(a.0).total_cmp(&distance(b.0)))
        .unwrap()
        .1
}

#[test]
fn tl072_preamp_example_amplifies_the_audio_band() {
    if !ngspice_available() {
        eprintln!("skipping tl072_preamp_example: ngspice not installed");
        return;
    }
    let json = include_str!("../examples/tl072_preamp.json");
    let raw = run_example(json, AnalysisKind::Ac);
    for freq in [20.0, 1e3, 20e3] {
        let gain = gain_at(&raw, freq);
        assert!((gain - 11.0).abs() < 0.1, "{freq} Hz: {gain}");
    }
    // 3 MHz of bandwidth shared by a gain of 11.
    let corner = gain_at(&raw, 3e6 / 11.0) / 11.0;
    assert!((0.6..0.8).contains(&corner), "{corner}");

    let raw = run_example(json, AnalysisKind::Tran);
    let (min, max) = range(&raw.real_series("v(out)").expect("v(out)"));
    assert!(
        (max - 1.1).abs() < 0.03 && (min + 1.1).abs() < 0.03,
        "{min}..{max}"
    );
}

#[test]
fn tl072_filter_example_is_a_second_order_low_pass() {
    if !ngspice_available() {
        eprintln!("skipping tl072_filter_example: ngspice not installed");
        return;
    }
    let json = include_str!("../examples/tl072_filter.json");
    let raw = run_example(json, AnalysisKind::Ac);
    assert!((gain_at(&raw, 10.0) - 1.0).abs() < 0.01);
    // Corner at 1/(2 pi 10k sqrt(10n 22n)), Q = sqrt(22/10)/2.
    let corner = gain_at(&raw, 1073.0);
    assert!((0.69..0.8).contains(&corner), "{corner}");
    // 40 dB per decade above it.
    let decade = gain_at(&raw, 10_730.0);
    assert!((0.008..0.012).contains(&decade), "{decade}");
    run_example(json, AnalysisKind::Tran);
}
