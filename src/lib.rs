//! rspice library: simulation runner and ngspice rawfile parsing.
//!
//! The GUI binary builds on top of this crate; keeping the simulation
//! pipeline GUI-free makes it testable without a display.

pub mod sim;
