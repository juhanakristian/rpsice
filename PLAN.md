# rspice v0.1 — Plan

Circuit design and simulation GUI written in Rust with egui. Simulation is
performed by an external ngspice binary.

## Vision / definition of done

A desktop app where a user can draw a small analog circuit on a schematic
canvas, configure OP/DC/AC/TRAN analyses, run them via ngspice, and inspect
the resulting waveforms — then save and reload the project.

**Acceptance test for v0.1:** draw an RC low-pass filter (V, R, C, GND), run
AC and TRAN, plot V(out), save the project, close the app, reopen it, re-run.
All on a stock machine with ngspice installed via brew/apt.

## Key architectural decisions

| Decision | Choice | Rationale |
|---|---|---|
| ngspice coupling | Subprocess, batch mode (`ngspice -b`), ASCII rawfile output | No FFI/unsafe, works with stock installs, testable without a GUI |
| Output format | ASCII rawfile, forced via `set filetype=ascii` in a `.control` block | Human-readable, easy golden-file tests |
| Runs | One ngspice invocation per enabled analysis | 1:1 mapping run → rawfile → plot tab; simpler parser; runs can go in parallel |
| GUI | `eframe` (desktop), `egui_plot` for waveforms | Standard egui stack, no web target in 0.1 |
| Persistence | Schematic as JSON (serde); ngspice path in config file | Netlist is *generated*, not stored |
| Undo/redo | Snapshot-based (clone schematic per mutation) | Schematics are tiny; far simpler than a command pattern |

## Scope

**In:** components R, C, L, V (DC/SIN/PULSE), I (DC), GND, net labels;
Manhattan wire routing with junction dots; move/rotate/delete/marquee-select;
undo/redo; analysis dialogs (OP, TRAN, AC decade/octave/lin, DC sweep); live
ngspice console output with cancel; signal picker + multi-trace plots; OP
results as a node-voltage table; save/load project; bundled examples (voltage
divider, RC filter, RLC); ngspice auto-detection + path override in settings.

**Stretch:** diode with auto-emitted default `.model`; plot cursors with
value readout.

**Explicit non-goals for 0.1:** subcircuits/hierarchy, BJT/MOSFET and
`.model`/`.lib` management, `.step` param sweeps, digital/mixed-signal, OP
values annotated on the schematic, libngspice embedding,
installers/packaging, web build.

## Module layout

The crate splits into a GUI-free library (`src/lib.rs`, unit/integration
testable without a display) and the GUI binary on top of it.

```
Library (rspice::):
  schematic/     model: Component, Rotation, Schematic (grid coords, bounds)
  sim/           ngspice runner (spawn, stream stdout/stderr, cancel)
  sim/rawfile.rs ASCII rawfile parser → RawFile { variables, data }
  netlist/       schematic → SPICE netlist text        (ticket 05)
  analysis.rs    analysis settings and .op/.dc/.ac/.tran lines (ticket 08)
  project/       JSON save/load, app config             (ticket 07)

Binary (src/main.rs):
  main.rs        eframe bootstrap
  app.rs         AppState, panel layout, menu bar
  editor.rs      canvas: grid, pan/zoom, tools (select/place), symbol drawing
  plot/          waveform panel, trace selection          (lives in app.rs for now)
```

Dependencies: `eframe`, `egui_plot`, `serde`, `serde_json`, `rfd` (file
dialogs), `anyhow` + `thiserror`, `tracing`, `tempfile`.

## Milestones

Each milestone leaves the app in a runnable state.

1. **M0 — Skeleton & tooling (S):** deps, empty eframe window with panel
   layout, fmt/clippy/test wiring.
2. **M1 — Simulation spine (S):** thin end-to-end slice first — hardcoded RC
   netlist → ngspice subprocess → parse rawfile → plot. Includes ngspice
   detection and a friendly error if missing. De-risks the entire pipeline
   before any editor work.
3. **M2 — Editor core (L, biggest chunk):** grid, pan/zoom,
   place/move/rotate/delete components, wire drawing, junctions, selection,
   snapshot undo/redo.
4. **M3 — Netlist & persistence (M):** connectivity resolution, auto net
   naming (`net0…`, `0` for ground, labels rename), value-edit dialogs,
   pre-run validation (≥1 ground, values present, DC-sweep source exists),
   netlist preview panel, JSON save/load.
5. **M4 — Analyses & results (M):** four analysis dialogs, per-analysis runs
   with live console + cancel, signal picker, multi-trace plots, OP table.
6. **M5 — Polish & release (S–M):** error surfacing (ngspice errors →
   console with offending netlist line), keyboard shortcuts, examples menu,
   setup docs (`brew install ngspice`), version bump and tag.

## Testing strategy

- **Unit (golden):** schematic → expected `.cir` text; rawfile parser against
  ngspice ASCII outputs for all four analyses, including AC complex values
  (real/imag pairs).
- **Integration:** run real ngspice on a voltage divider and an RC transient;
  skipped gracefully when ngspice isn't installed.
- **Manual:** GUI interaction checklist per release.

## Risks & mitigations

- **ngspice missing/mislocated** → auto-detect on PATH, settings override,
  clear setup instructions, tests skip.
- **Rawfile edge cases** → golden tests per analysis type; ASCII format only.
- **Editor scope creep** → hard non-goals above; Manhattan routing only;
  semiconductors deferred.
- **Cross-platform process handling** → `std::process::Command` without a
  shell; document per-OS install paths.

## Tickets

Broken down into tracer-bullet tickets under `.scratch/v0-1/issues/`
(local-file tracker). Each ticket declares its blocking edges.
