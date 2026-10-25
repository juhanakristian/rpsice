# rspice — Plan

Current release line: **v0.2 — Labels & measurement**. v0.1 (linear circuits:
draw → simulate → plot) shipped and is tagged `v0.1.0`.

Circuit design and simulation GUI written in Rust with egui. Simulation is
performed by an external ngspice binary.

## Vision / definition of done (v0.2)

v0.1 made the loop work. v0.2 makes the results **nameable and measurable**:
users can name nets, measure waveforms with cursors, read operating points on
the canvas, edit wires in place, export the generated deck, and get warned
before losing unsaved work.

**Acceptance test for v0.2:** load the RC low-pass example (nets labelled
`in`/`out`), run TRAN + AC, see `v(out)` plotted, measure the corner with
cursors, toggle OP annotations after an OP run, drag a wire endpoint, export
the netlist to `.cir`, then trigger the unsaved-changes prompt, save, reopen,
and re-run with labels and analyses restored.

## Key architectural decisions

| Decision | Choice | Rationale |
|---|---|---|
| ngspice coupling | Subprocess, batch mode (`ngspice -b`), ASCII rawfile | No FFI/unsafe, works with stock installs, testable without a GUI |
| Output format | ASCII rawfile via `set filetype=ascii` in `.control` | Human-readable, golden-file tests |
| Runs | One ngspice process per enabled analysis | 1:1 run → rawfile → tab; parallel |
| GUI | `eframe` / `egui_plot` | Standard egui stack, desktop only |
| Persistence | Versioned JSON; netlist is generated, never stored | Human-editable projects |
| Net labels | First-class entities anchored to grid points; same name merges nets, case-insensitive | SPICE-like global node names; avoids long return wires |
| Auto net names | `net0…`, `0` for ground; labels win; auto names skip reserved/label names | Stable, collision-free netlists |
| Project format | **Version 2** (labels + analyses); v1 files load with no labels, v2 written | Labels are additive; migration stays one serde default |
| Dirty tracking | Compare schematic + analyses against the last saved/loaded snapshot | Undoing back to the saved state is clean; no false dirty |
| Undo/redo | Snapshot-based | Schematics are tiny |
| Measurement | Plot cursors + OP values annotated on the canvas | Answers “what is this value?” at the point of interest |

## Scope

**In for v0.2:** net labels (place/edit/move/delete, merging, validation);
wire endpoint dragging and whole-segment translation; netlist export to
`.cir`; plot A/B cursors with a value/Δ table (AC on the log-frequency axis);
OP node-voltage and source-current annotations on the schematic; analyses
persisted in project files; unsaved-changes guard on New/Open/example/Quit;
examples relabelled (`in`/`out`).

**Explicit non-goals for v0.2:** semiconductor devices, `.model`/`.lib`
management, subcircuits/hierarchy, `.step` sweeps, digital/mixed-signal,
vertex insertion or full wire reshaping, libngspice embedding, prebuilt
binaries or installers, CI, web build.

## Module layout

GUI-free library (`src/lib.rs`) plus the egui binary.

```
Library (rspice::):
  schematic/     components, wires, labels, connectivity, validation model
  netlist/       schematic → SPICE deck, validation, value parsing
  analysis.rs    analysis settings and .op/.dc/.ac/.tran lines
  sim/           ngspice runner and ASCII rawfile parser
  project/       versioned JSON projects (v2) and app settings

Binary (src/main.rs):
  app.rs         panels, menus, dialogs, results tabs, dirty guard, export
  editor.rs      canvas, tools, symbol drawing, undo, wire drag, labels UI
```

## Milestones

1. **M1 — Label spine (M):** label entities, connectivity merging, naming
   rules, validation, netlist integration. No UI beyond rendering yet.
2. **M2 — Editing & persistence (M):** label tool/editing, wire dragging,
   project format 2 (labels + analyses), dirty baseline and prompts.
3. **M3 — Measurement (M):** netlist export, plot cursors with readout,
   OP annotations on the canvas.
4. **M4 — Release (S):** relabelled examples, README/CHANGELOG, version bump,
   acceptance run, tag.

## Testing strategy

- **Unit:** label naming/merge/conflict/ground/detached rules; netlist golden
  files with labels; project v1→v2 load and v2 round trip; dirty detection;
  cursor sampling/delta; OP value formatting and net mapping; wire drag.
- **Integration (real ngspice, skipped when absent):** labelled RC example
  produces `v(out)` in TRAN and AC rawfiles; examples still simulate; export
  deck is byte-identical to the preview.
- **Manual:** v0.2 acceptance walkthrough in the README.

## Risks & mitigations

- **Surprising label merges** → case-insensitive matching, reserved names, and
  a console warning listing disjoint groups that were joined.
- **Detached labels after wire edits** → labels stay at their point, validation
  warns, and they reattach when a wire/pin returns.
- **Stale OP annotations** → cleared on any schematic or analysis change and
  on runs that do not include OP.
- **Dirty-guard blocking quit** → modal with Save/Discard/Cancel; the close
  request is deferred, never dropped.
- **Format v2 drift** → v1 import covered by tests; future breaking changes may
  reject old versions instead of migrating.

## Tickets

Broken down into tracer-bullet tickets under `.scratch/v0-2/issues/`
(local-file tracker). Edges:

```
01 labels model/connectivity
02 label tool/canvas            ← 01
03 netlist auto-names/examples  ← 01
04 wire drag                    ← —
05 project v2 + dirty baseline  ← 01
06 dirty guard prompts          ← 05
07 export netlist               ← —
08 plot cursors                 ← —
09 OP annotations               ← —
10 docs/release                 ← 02,03,04,05,06,07,08,09
```
