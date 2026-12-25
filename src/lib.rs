//! rspice library: simulation runner and ngspice rawfile parsing.
//!
//! The GUI binary builds on top of this crate; keeping the simulation
//! pipeline GUI-free makes it testable without a display.

pub mod analysis;
pub mod models;
pub mod netlist;
pub mod project;
pub mod schematic;
pub mod sim;
