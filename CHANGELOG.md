# Changelog

All notable changes to rspice are documented in this file.

## [0.4.0] - 2026-12-26

Op-amps, ideal and real.

### Added

- Ideal op-amp with adjustable gain and optional output limits, and an inverting amplifier example.
- Real op-amps with V+ and V- supply pins: bundled, simplified LM358 and
  TL072 models, and pasted `.subckt` blocks in the Models window.
- Examples: an LM358 amplifier, and a TL072 audio preamp and low-pass filter.
- `F` flips the part being placed, or the selected ones, top to bottom. The
  supply pins of a real op-amp stay where they are, so V+ remains on top.

### Compatibility

- The project format is still version 2, but rspice 0.3 can't open files with
  op-amps.

## [0.3.0] - 2026-12-25

Non-linear circuits: diodes, transistors and device models.

### Added

- Diodes, NPN/PNP transistors and N/P-channel MOSFETs, with pin letters shown
  on hover, selection and placement.
- Bundled models: 1N4148, 1N4007, 2N3904, 2N3906, 2N7000, IRF540 and IRF9540.
  The MOSFETs are simplified level-1 approximations.
- View → Models… for a project's own `.model` cards (D, NPN, PNP, NMOS, PMOS
  and VDMOS): add, edit, duplicate and delete, checked while typing.
- Model, area and W/L/M settings in the component dialog.
- Extra SPICE directives in the Simulate dialog, limited to simulator settings
  such as `.options`, `.ic` and `.temp`.
- Bridge rectifier, common-emitter amplifier and MOSFET switch examples.
- Toolbar icons with tooltips, replacing the letters.

### Changed

- Names and values sit beside vertical parts instead of on their wires, and
  SIN/PULSE sources show their waveform instead of an unused DC value.
- AC plots label every decade.
- Runs open on the first tab with curves instead of the OP table.
- Examples can bring their own analysis settings.

### Fixed

- "ID clash" warnings on the OP results tab.
- The view controls no longer get pushed out of the toolbar by long hints.
- Line breaks in component fields of a crafted project file could add lines to
  the netlist, including ngspice commands; they are now rejected.

### Compatibility

- The project format is still version 2. rspice 0.2 can't open files with the
  new parts, and ignores custom models and directives.

### Security

- A project file could make ngspice run shell commands through a part's
  designator. Designators must now be plain names that start with the part's
  letter. Earlier versions are affected: don't run projects from people you
  don't trust with them.

## [0.2.0] - 2026-10-25

### Added

- Net labels: place/rename/move/delete named nets, case-insensitive merging,
  and validation against conflicts, ground labels and reserved names.
- Wire endpoint dragging and whole-segment translation.
- Plot cursors with A/B handles and a per-signal A/B/Δ readout table.
- Operating-point annotations: node voltages and source currents drawn on the
  schematic from the latest OP run.
- File → Export netlist… writes the circuit plus enabled analyses as `.cir`.
- Unsaved-changes prompt (Save/Discard/Cancel) on New, Open, example load and
  window close.
- Analyses are now saved in project files.
- Examples use named nets (`in`/`out`, `drive`/`out`).

### Changed

- Project format is now version 2; version 1 files still load with default
  analyses and no labels.

## [0.1.0] - 2026-10-19

Labels and measurement: name nets, measure waveforms, read operating points
on the canvas, edit wires, export netlists, and protect unsaved work.

### Added

- Schematic editor with snap grid, pan/zoom, and R/C/L/V/I/GND symbols.
- Manhattan wire routing with junction dots; net connectivity resolved by
  union-find; unconnected pins flagged on the canvas.
- Component editing: designators, values, and DC / SIN / PULSE source
  waveforms plus AC amplitude.
- Snapshot undo/redo (place, move, rotate, delete, wire, edits) bound to
  Ctrl/Cmd+Z and Ctrl/Cmd+Shift+Z, with status bar and keyboard-shortcut help.
- Netlist generation with engineering-suffix value parsing, automatic net
  names (`0` for ground), and pre-run validation in the console.
- OP, TRAN, AC and DC sweep analyses; one ngspice run per enabled analysis,
  in parallel, with live console output and cancel.
- Results tabs: multi-trace plots, log-frequency AC magnitude/phase views,
  and an OP node-voltage/branch-current table.
- Versioned JSON project save/load with native file dialogs.
- Settings dialog for the ngspice executable path, persisted per platform.
- Bundled voltage-divider, RC low-pass, and RLC-resonator examples.
