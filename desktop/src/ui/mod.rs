//! Views. They read state and send actions; they never run tools themselves.

mod controls;
mod log_drawer;
mod shell;
mod window_frame;

pub use shell::{Shell, bind_keys};
