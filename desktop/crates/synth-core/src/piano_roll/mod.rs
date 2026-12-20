//! Piano-roll logic (ports `src/core/piano-roll/`): viewport, snapping, grid, key column,
//! input interpretation, note editing, hit testing, gestures and descriptions. Pure geometry
//! and data, no GUI, so the egui piano roll only draws and forwards input.

pub mod describe;
pub mod edit_keys;
pub mod edit_ops;
pub mod gesture;
pub mod grid;
pub mod hit_test;
pub mod input;
pub mod keys;
pub mod notes;
pub mod overlap;
pub mod snap;
pub mod viewport;
