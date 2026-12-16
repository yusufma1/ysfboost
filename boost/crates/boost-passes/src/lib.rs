//! Boost GPU passes: EASU/RCAS upscale, optical flow, frame generation,
//! static HUD mask, late warp, present, debug views, overlay and governor.

pub mod debugview;
pub mod flow;
pub mod framegen;
pub mod governor;
pub mod mask;
pub mod overlay;
pub mod pacer;
pub mod present;
pub mod state;
pub mod upscale;
pub mod warp;
