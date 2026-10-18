//! ngspice subprocess runner.
//!
//! Writes the deck to a fresh temp directory, runs `ngspice -b` with piped
//! output streamed into a shared log, and parses the resulting ASCII
//! rawfile. The deck is expected to contain a `.control` block that sets
//! `set filetype=ascii` and writes `output.raw` (see [`rc_demo_deck`]).
//!
//! The runner is GUI-agnostic: progress is signalled through a `wake`
//! callback (the egui app passes `Context::request_repaint`).

mod rawfile;

pub use rawfile::{ParseError, RawFile, RawVariable, Value};

use std::io::{BufRead, BufReader, Read};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};

use anyhow::{Context as _, anyhow};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SimStatus {
    #[default]
    Idle,
    Running,
    Done,
    Failed,
    Cancelled,
}

#[derive(Default)]
struct Shared {
    status: SimStatus,
    log: String,
    result: Option<Result<RawFile, String>>,
    child: Option<Arc<Mutex<Child>>>,
    cancel_requested: bool,
}

/// Maximum log size kept in memory; older lines are dropped.
const LOG_CAP: usize = 256 * 1024;

/// Handle to a (possibly) running ngspice process, cloneable and shareable
/// with the UI thread.
#[derive(Clone, Default)]
pub struct SimHandle {
    inner: Arc<Mutex<Shared>>,
}

impl SimHandle {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn status(&self) -> SimStatus {
        self.inner.lock().unwrap().status
    }

    pub fn is_running(&self) -> bool {
        self.status() == SimStatus::Running
    }

    pub fn log(&self) -> String {
        self.inner.lock().unwrap().log.clone()
    }

    /// Take the finished run's result, leaving `None` behind.
    pub fn take_result(&self) -> Option<Result<RawFile, String>> {
        self.inner.lock().unwrap().result.take()
    }

    /// Start a run. No-op if a run is already in progress.
    ///
    /// `wake` is called (from worker threads) whenever new log output or the
    /// final result is available.
    pub fn start(&self, deck: &str, ngspice_path: &str, wake: impl Fn() + Send + Sync + 'static) {
        {
            let mut s = self.inner.lock().unwrap();
            if s.status == SimStatus::Running {
                return;
            }
            s.status = SimStatus::Running;
            s.cancel_requested = false;
            s.result = None;
            s.log.push_str("--- starting ngspice ---\n");
        }
        let inner = self.inner.clone();
        let deck = deck.to_string();
        let ngspice_path = ngspice_path.to_string();
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(wake);
        std::thread::spawn(move || {
            let outcome = run_deck(&deck, &ngspice_path, &inner, &wake);
            let mut s = inner.lock().unwrap();
            s.child = None;
            match outcome {
                Ok(raw) => {
                    s.log
                        .push_str(&format!("--- done: {} points ---\n", raw.num_points()));
                    s.status = SimStatus::Done;
                    s.result = Some(Ok(raw));
                }
                Err(e) if s.cancel_requested => {
                    s.log.push_str("--- cancelled ---\n");
                    s.status = SimStatus::Cancelled;
                    s.result = Some(Err(e.to_string()));
                }
                Err(e) => {
                    s.log.push_str(&format!("--- failed: {e} ---\n"));
                    s.status = SimStatus::Failed;
                    s.result = Some(Err(e.to_string()));
                }
            }
            drop(s);
            wake();
        });
    }

    /// Request cancellation: kill the ngspice process if it is running.
    pub fn cancel(&self) {
        let mut s = self.inner.lock().unwrap();
        s.cancel_requested = true;
        if let Some(child) = &s.child {
            let _ = child.lock().unwrap().kill();
        }
    }
}

/// The built-in demo deck for ticket 02: 1V step into a 1k/1µF RC low-pass.
pub fn rc_demo_deck() -> String {
    concat!(
        "* rspice RC demo\n",
        "V1 in 0 DC 1\n",
        "R1 in out 1k\n",
        "C1 out 0 1u\n",
        ".tran 1u 10m uic\n",
        ".control\n",
        "  set filetype=ascii\n",
        "  run\n",
        "  write output.raw\n",
        ".endc\n",
        ".end\n",
    )
    .to_string()
}

fn run_deck(
    deck: &str,
    ngspice_path: &str,
    inner: &Arc<Mutex<Shared>>,
    wake: &Arc<dyn Fn() + Send + Sync>,
) -> anyhow::Result<RawFile> {
    let dir = tempfile::tempdir().context("creating temp directory")?;
    std::fs::write(dir.path().join("circuit.cir"), deck).context("writing netlist")?;

    let mut child = Command::new(ngspice_path)
        .arg("-b")
        .arg("circuit.cir")
        .current_dir(dir.path())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => anyhow!(
                "ngspice executable '{ngspice_path}' not found. \
                 Install ngspice (e.g. `brew install ngspice` / `sudo apt install ngspice`) \
                 or configure its path in Settings."
            ),
            _ => anyhow!("failed to start ngspice: {e}"),
        })?;

    let stdout = child.stdout.take().expect("piped stdout");
    let stderr = child.stderr.take().expect("piped stderr");
    let child = Arc::new(Mutex::new(child));
    inner.lock().unwrap().child = Some(child.clone());

    let readers: Vec<_> = [Box::new(stdout) as Box<dyn Read + Send>, Box::new(stderr)]
        .into_iter()
        .map(|stream| {
            let inner = inner.clone();
            let wake = wake.clone();
            std::thread::spawn(move || {
                for line in BufReader::new(stream).lines() {
                    match line {
                        Ok(line) => {
                            {
                                let mut s = inner.lock().unwrap();
                                s.log.push_str(&line);
                                s.log.push('\n');
                                if s.log.len() > LOG_CAP {
                                    let cut = s.log.len() - LOG_CAP / 2;
                                    s.log.drain(..cut);
                                }
                            }
                            wake();
                        }
                        Err(_) => break, // stream closed
                    }
                }
            })
        })
        .collect();

    // Poll for exit so cancel() can kill the process promptly.
    let status = loop {
        {
            let mut ch = child.lock().unwrap();
            if let Some(status) = ch.try_wait().context("waiting for ngspice")? {
                break status;
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    for r in readers {
        let _ = r.join();
    }

    if inner.lock().unwrap().cancel_requested {
        return Err(anyhow!("cancelled by user"));
    }
    if !status.success() {
        return Err(anyhow!(
            "ngspice exited with {status}; see console output above"
        ));
    }

    let raw_path = dir.path().join("output.raw");
    let text = std::fs::read_to_string(&raw_path)
        .with_context(|| format!("ngspice produced no {}", raw_path.display()))?;
    Ok(RawFile::parse(&text)?)
}
