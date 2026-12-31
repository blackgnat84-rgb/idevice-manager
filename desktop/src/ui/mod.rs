//! Views. They read state and send actions; they never run tools themselves.

mod controls;
mod device_info;
mod firmware_view;
mod log_drawer;
mod ramdisk_view;
mod restore_view;
mod settings_view;
mod shell;
mod window_frame;

pub use shell::{Shell, bind_keys};

/// A Tokio runtime for view tests, which the app normally creates in main.
#[cfg(test)]
pub fn test_runtime() -> tokio::runtime::Handle {
    static RUNTIME: std::sync::OnceLock<tokio::runtime::Runtime> = std::sync::OnceLock::new();
    RUNTIME
        .get_or_init(|| tokio::runtime::Runtime::new().unwrap())
        .handle()
        .clone()
}
