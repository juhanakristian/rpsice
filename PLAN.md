# rspice — Plan

Current release line: **v0.4 — Op-amps**. Earlier lines: v0.1 (linear
circuits), v0.2 (labels & measurement) and v0.3 (non-linear circuits).

Circuit design and simulation GUI written in Rust with egui. Simulation is
performed by an external ngspice binary.

## v0.4 — Op-amps

An op-amp is one part with two levels of detail: ideal by default, so a
beginner can use it without a supply, or a real part once a model is picked.

**Acceptance test for v0.4:** run the inverting amplifier and see a gain set by
its two resistors; set output limits and see it clip; run the LM358 amplifier
and both TL072 examples; paste a five-pin `.subckt` in **View → Models…**, use
it on an op-amp, save, reopen and rerun.

| Decision | Choice | Rationale |
|---|---|---|
| Ideal op-amp | `E` source with a fixed gain; a `B` source with `tanh` when limits are set | Simple and fast; a smooth limit converges |
| Real op-amp | `X` call to a five-pin `.subckt` | The form manufacturers publish |
| Pin order | `* rspice pins:` comment, then node names, then the usual order, which the user is told about | Files don't agree on an order |
| Subcircuit safety | Allow-list of element types and commands; `*#` lines, includes and code models refused | ngspice can start programs from these |
| Supply pins | V+ on top (or right), whatever the rotation or flip | How schematics are drawn; `F` then only swaps the inputs |
| Bundled parts | Own simplified LM358 and TL072 | Manufacturers' files can't be redistributed freely |

**Not in v0.4:** general subcircuits and hierarchy, op-amps with other pin
counts, several subcircuits in one model, PSpice-only syntax, `.lib`/`.include`
import. No manufacturer's model file has been tested yet.

## Vision / definition of done (v0.3)

v0.2 made linear results nameable and measurable. v0.3 adds the parts that
make analog electronics interesting: **diodes, NPN/PNP BJTs and N/P
enhancement MOSFETs**, backed by a model system that beginners can use out of
the box and experienced users can extend.

**Acceptance test for v0.3:** load the bundled bridge rectifier, run TRAN
and see the filtered output; load the common-emitter amplifier, run OP and AC
and see midband gain; load the N-MOSFET switch, pulse the gate and see it
switch; open **View → Models**, duplicate a built-in card, edit it and use it
on a device; add an `.options` directive, save the project, reopen it, and
rerun with models and directives restored.

## Key architectural decisions

| Decision | Choice | Rationale |
|---|---|---|
| ngspice coupling | Subprocess, batch mode, ASCII rawfile | No FFI/unsafe, stock installs, testable headless |
| Runs | One ngspice process per enabled analysis | 1:1 run → rawfile → tab; parallel |
| Non-linear devices | Diode, NPN/PNP BJT, N/P enhancement MOSFET | Shared named-pin/model infrastructure; MOSFET variants cost little once it exists |
| MOSFET terminals | 3-pin D/G/S with bulk tied to source in the netlist | Discrete board-level parts; 4-pin/IC variants are a non-goal |
| Models | Bundled read-only library + **project-embedded custom cards**, resolved by name | Working parts out of the box; custom work is portable; future model fixes propagate |
| Model cards | One entry per model; first line `.model <name> <type>(…)`, `+` continuations allowed | Supports long VDMOS-style cards without type-specific forms |
| Instance parameters | Area for D/Q; W/L/M for MOSFETs | Covers the useful cases, keeps netlist generation predictable |
| Model edits | Project-level and dirty-tracked; **not** part of schematic undo | Text editors keep their own undo; mixing model histories into snapshots is overkill |
| Netlist | Referenced `.model` cards, then extra directives, then analyses | Clean decks; unused cards cannot break a run |
| Project format | Stays at **version 2**; custom models, directives and device fields are optional additions | No users yet, so telling old builds to update isn't worth a bump |
| Directives | Allow-list of simulator settings | ngspice runs shell commands from `.control` blocks and included files, so a shared project could otherwise execute code |
| Convergence | Surface ngspice diagnostics; “Extra SPICE directives” escape hatch | Covers `.options`/`.nodeset`/`.ic` without a solver-options rabbit hole |
| Palette | Flat wrapping toolbar, separate polarity buttons | One-click placement; kind/symbol/model filter stay consistent |
| Pin labels | Shown on hover/selection (`A/K`, `C/B/E`, `D/G/S`) | Teaching aid without permanent clutter |
| OP overlay | Node voltages + source currents only (unchanged) | Device-current annotations are a stretch item |

## Scope

**In for v0.3:** diode, NPN/PNP, N/P-MOSFET components with symbols, named
pins and rotation; bundled model library (1N4148, 1N4007, 2N3904, 2N3906,
2N7000, IRF540, IRF9540); custom model cards with a Models window (add/edit/delete,
duplicate-to-custom, validation); device dialogs with model selection and
instance parameters; `.model` and extra-directive emission; pre-run validation
for models/params; three non-linear examples; ngspice
integration tests.

**Explicit non-goals for v0.3:** 4-terminal MOSFETs/IC-style bulk, JFETs,
LEDs/Zeners/Schottky as first-class parts (usable via custom diode cards),
op-amps (added in v0.4), `.lib`/`.include` import, subcircuits/hierarchy,
`.step` sweeps,
digital/mixed-signal, automatic convergence ladders, device-current OP
annotations, prebuilt binaries/installers/CI, web build.

## Module layout

GUI-free library (`src/lib.rs`) plus the egui binary.

```
Library (rspice::):
  schematic/     components (linear + non-linear), wires, labels, connectivity
  models/        model kinds, card parser, bundled library, model store
  netlist/       schematic + models + directives → SPICE deck, validation
  analysis.rs    analysis settings and .op/.dc/.ac/.tran lines
  sim/           ngspice runner and ASCII rawfile parser
  project/       versioned JSON projects and app settings

Binary (src/main.rs):
  app.rs         panels, menus, dialogs, results tabs, cursors, models window
  editor.rs      canvas, tools, symbols, labels, undo, OP overlay
  format.rs      engineering-number formatting
```

## Milestones (v0.3)

1. **M1 — Device spine (L):** non-linear kinds, pins/pin names, symbols and
   palette; model card type/parser and the bundled library.
2. **M2 — Models & netlists (L):** model store + validation, device/model
   netlist emission, Models window, device edit dialog.
3. **M3 — Persistence & runs (M):** model/directive persistence, extra-directive UI and
   deck integration, non-linear example projects.
4. **M4 — Verification & release (S–M):** ngspice tests for every built-in
   card and the three acceptance circuits; docs, version bump, tag.

## Testing strategy

- **Unit:** model-card parsing (types, continuations, malformed), name/type
  resolution and collisions, device reference/type/parameter validation,
  golden netlists for D/Q/M (including MOS bulk = source and W/L/M), project
  round trip with models and directives, v1 migration, directive ordering.
- **Integration (real ngspice, skipped when absent):** every bundled model
  card simulates; rectifier TRAN output charges; common-emitter OP + AC shows
  midband gain; MOSFET switch toggles; custom model survives save/reload.
- **Manual:** the v0.3 acceptance walkthrough in the README.

## Risks & mitigations

- **Shipped cards are subtly invalid** → one ngspice integration test per
  built-in card, run in CI-less local `cargo test`.
- **Type/name resolution mistakes** → validation errors name the device and
  the model; custom names cannot shadow built-ins.
- **MOS pin/parameter confusion** → documented pin order, pin letters on
  hover, golden netlists, level-1 cards with W/L ratio defaults.
- **Convergence failures** → readable ngspice diagnostics plus the extra
  directives escape hatch.
- **Project drift** → round-trip and v1 migration tests; built-ins stored
  by name only.
- **Scope creep** → non-goal list above; device-current annotations and
  `.lib` import wait.

## Tickets (v0.3)

Broken down into tracer-bullet tickets under `.scratch/v0-3/issues/`
(local-file tracker). Edges:

```
01 non-linear kinds/pins        ← —
02 symbols/palette              ← 01
03 model card type/parser       ← —
04 bundled model library        ← 03
05 model store/validation       ← 03,04
06 device/model netlist         ← 01,03,04
07 Models window                ← 03,05
08 device edit dialog           ← 01,05,07
09 project format 3 (dropped)   ← 01,03
10 extra directives             ← 06,09
11 non-linear examples          ← 02,06,08,09
12 ngspice integration tests    ← 04,08,11
13 docs/release                 ← 02,05,06,07,08,09,10,11,12
```
