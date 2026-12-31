//! Views. They read state and send actions; they never run tools themselves.

mod controls;
mod device_info;
mod log_drawer;
mod restore_view;
mod shell;
mod window_frame;

pub use shell::{Shell, bind_keys};
