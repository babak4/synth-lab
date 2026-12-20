//! Visualisation maths (plan R1.6, ports `src/core/viz/`). Pure geometry in 0 to 1 plot
//! coordinates (x right, y up) so the egui painters only scale and stroke.

pub mod diagrams;
pub mod meter;
pub mod plots;
pub mod scope;
pub mod spectrum;

pub use plots::Point;
