# Changelog

All notable changes to rspice are documented in this file.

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
