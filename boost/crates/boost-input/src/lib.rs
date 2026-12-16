//! Raw mouse input with QPC timestamps, cursor queries, px-per-count
//! calibration, and Windows thread/timer helpers.

pub mod calibrate;
pub mod cursor;
pub mod qpc;
pub mod raw_mouse;
pub mod thread;

pub use calibrate::MouseCalibrator;
pub use cursor::{cursor_state, CursorState};
pub use raw_mouse::{InputState, RawMouse};
