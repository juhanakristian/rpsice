# rspice

A small circuit design and simulation GUI for desktop, written in Rust with
[egui](https://github.com/emilk/egui). You draw a schematic, configure SPICE
analyses, and the app runs them with an external [ngspice](https://ngspice.sourceforge.io/)
binary — results are plotted in-app. No FFI, no embedded simulator.

## Requirements

- Rust 1.85+ (the crate uses edition 2024)
- ngspice installed and on `PATH` (or configured in **File → Settings…**)

### Installing ngspice

| Platform | Command |
|---|---|
| macOS (Homebrew) | `brew install ngspice` |
| Debian / Ubuntu | `sudo apt install ngspice` |
| Fedora | `sudo dnf install ngspice` |

The app looks for `ngspice` on `PATH`. If yours lives elsewhere, open
**File → Settings…**, set the executable path, and save. The config file
lives at `<platform config dir>/rspice/settings.json`.

## Build and run

```sh
cargo run --release
```

## Quick tour

1. **Draw** — pick a part in the toolbar (hover an icon for its name) and
   click the canvas to place it. `R` rotates and `F` flips (top to bottom), both
   before placement and for selected parts. Hover or select a diode or transistor to
   see its pin letters (A/K, C/B/E, D/G/S).
2. **Wire** — press `W` (or the Wire button) and click grid points to route
   Manhattan wires. `Esc` ends a chain, `Esc` again leaves wire mode. Wires
   meeting at a T get a junction dot; crossing wires are *not* connected.
   Unconnected pins are ringed in red. With the Select tool, drag a selected
   wire's endpoint handle to resize it, or drag the middle to translate it.
3. **Label nets** — press `L` and click a wire or pin to name its net (`in`,
   `out`, …). Labels are case-insensitive; equal names join nets, while
   conflicting names on one net and labels on ground are rejected. `0` and
   `net<digits>` are reserved.
4. **Edit** — press `V` for the Select tool. Drag to move, drag empty space
   for a marquee, `Del` to delete, double-click for the component dialog.
   Sources get DC / SIN / PULSE parameters and an AC amplitude.
   Diodes and transistors get a model plus an area, or W/L/M for MOSFETs.
   **View → Models…** shows the bundled models and lets you paste in your own
   `.model` cards (D, NPN, PNP, NMOS, PMOS or VDMOS), which are saved with the
   project.
5. **Simulate** — open **Simulate → Configure analyses…** and enable any of
   OP, TRAN, AC and DC sweep. **Run** executes one ngspice process per enabled
   analysis, in parallel, with live console output and Cancel. The same dialog
   takes extra SPICE directives (`.options`, `.ic`, `.nodeset`, `.temp`,
   `.param`, `.func`, `.global`, `.save`), for example to help a circuit
   converge. Others are refused, because ngspice can run shell commands from
   `.control` blocks and included files.
6. **Inspect** — each analysis gets its own results tab. Tick node variables
   to plot them; AC tabs have a log-frequency axis and a magnitude/phase
   toggle; OP renders a node-voltage and branch-current table. Enable
   **Cursors** for A/B handles and a per-signal A/B/Δ readout.
   **View → Show operating point** annotates node voltages and source
   currents on the schematic after an OP run.
7. **Persist** — projects save as versioned JSON (format 2, including net
   labels, analysis settings, custom models and directives). **File → Export netlist…** writes the
   preview deck as `.cir`. Drafts prompt Save/Discard/Cancel before being
   replaced or closed. Undo with `Ctrl/Cmd+Z`, redo with `Ctrl/Cmd+Shift+Z`.
8. **Navigate** — middle- or right-drag pans, the wheel zooms around the
   cursor, and **Reset view** restores the default view.

**File → Examples** loads a voltage divider, an RC low-pass filter, an RLC
resonator, a bridge rectifier, a common-emitter amplifier, a MOSFET switch,
an inverting op-amp amplifier, an LM358 amplifier on one supply, or a TL072
audio preamp or low-pass filter on ±12 V,
each ready to run with its analyses preset and the output net labelled `out`.

The bridge rectifier turns a 10 V, 50 Hz sine into smoothed DC with four
1N4007 diodes: run it and tick `v(out)` to see the capacitor hold the output
near 8 V with a 100 Hz ripple. Remove `C1` to see the bare full-wave shape.

The common-emitter amplifier biases a 2N3904 near mid-supply and amplifies a
5 mV, 1 kHz sine about 150 times, inverted; the AC tab shows its passband. The
MOSFET switch drives a 2N7000 with a 5 V pulse, pulling `out` from 12 V to
nearly 0 V.

A new op-amp is ideal: it amplifies the difference between its inputs by a fixed
gain (100k unless you change it) and has no supply pins. Double-click it to set
its lowest and highest output voltage, which stand in for the supply; leave them
empty and the output is unlimited.

To use a real part instead, pick its model in the same dialog. The symbol then
gets V+ and V- pins to wire to a supply; V+ stays on top when you turn or flip the
op-amp, or on the right if its output points up or down. The bundled LM358 and TL072 are simplified
models written for rspice. For other parts, open **View → Models…**, press **New
model** and paste the manufacturer's `.subckt` block; it needs exactly five pins.
If rspice can't tell which pin is which, it assumes the usual order (in+, in-,
V+, V-, out) and says so. Commands, included files and code models are refused.
Some manufacturers' models use PSpice features that ngspice doesn't know.

## Acceptance walkthrough

1. **File → Examples → RC low-pass filter**.
2. **Simulate → Configure analyses…**: enable AC (decade, 10 points, 1 Hz to
   1 MHz) alongside the default TRAN, then **Run**.
3. In the **TRAN** tab, tick `v(out)` — the node charges to ~1 V.
   In the **AC** tab, tick `v(out)` and switch between **Magnitude** and
   **Phase** — the magnitude rolls off at the ~159 Hz corner and phase
   approaches −90°.
4. Toggle **Cursors** and drag A/B to read values and Δ at two points.
5. Enable OP in **Simulate…**, run it, then use **View → Show operating
   point** to see node voltages and source currents on the canvas.
6. Drag a wire endpoint, then **File → Export netlist…** and inspect the
   `.cir`. Try **File → New** — the unsaved-changes prompt appears; choose
   **Cancel**.
7. **File → Save**, quit, reopen with **File → Open…**, and **Run** again:
   labels and analysis settings are restored.

Non-linear circuits:

1. **File → Examples → Bridge rectifier**, **Run**: `v(out)` settles between
   about 7.9 and 8.6 V.
2. **File → Examples → Common-emitter amplifier**, **Run**: the AC tab shows a
   gain of about 150 between roughly 1 kHz and 1 MHz, and the TRAN tab an
   inverted sine.
3. **File → Examples → MOSFET switch**, **Run**: `v(out)` drops to nearly 0 V
   while `v(gate)` is high.
4. **View → Models…**: select 2N7000, **Duplicate to edit**, change `VTO=2` to
   `VTO=4`, and **Save**. Double-click `M1` and pick `2N7000_2`.
5. **Simulate → Configure analyses…**: enter `.options reltol=1e-4` under
   **Extra SPICE directives** and **Run**. Both show up in the netlist preview.
6. Save, reopen and **Run** again: the model and directive are restored.

Op-amps:

1. **File → Examples → Inverting op-amp amplifier**, **Run**: `v(out)` is an inverted,
   amplified copy of the input. Double-click `U1`, set output limits smaller than
   that swing, and **Run** again: the peaks are cut off.
2. Run the LM358 example and both TL072 examples.
3. Select `U1` in one of them and press `F`: the inputs swap, V+ stays on top.

## Tests

```sh
cargo test
```

Unit tests cover the schematic model, connectivity, device models, netlist
generation,
analysis lines and rawfile parsing. Integration tests exercise the full
draw → netlist → ngspice → results path and the bundled examples; they skip
themselves when ngspice is not installed.

## Layout

```
src/
  schematic/   components, wires, union-find connectivity
  models/      model cards, bundled library (builtin.lib), project models
  netlist/     schematic → SPICE deck, directives, validation, value parsing
  analysis.rs  OP/DC/AC/TRAN configuration and analysis lines
  sim/         ngspice process runner and ASCII rawfile parser
  project/     versioned JSON projects and app settings
  editor.rs    canvas, tools, symbol drawing, labels, undo, OP overlay
  models_window.rs  View → Models… window
  multiline.rs keyboard focus of multi-line text editors
  format.rs    engineering-number and axis formatting
  app.rs       panels, menus, dialogs, results tabs, cursors, dirty guard
examples/      bundled example projects
```
