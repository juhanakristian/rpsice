//! End-to-end test of the simulation spine against a real ngspice binary.
//! Skipped gracefully when ngspice is not installed.

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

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
