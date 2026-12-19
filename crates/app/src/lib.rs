//! e-reader application: user interface and platform code.

mod app;
#[cfg(feature = "devtools")]
mod devtools;
mod logging;
mod platform;
mod reader;

slint::include_modules!();

/// Starts the desktop application and returns once its window is closed.
#[cfg(not(target_os = "android"))]
pub fn run() -> anyhow::Result<()> {
    logging::init();
    let launch = app::Launch::from_args(std::env::args_os().skip(1))?;
    app::run(launch)
}
