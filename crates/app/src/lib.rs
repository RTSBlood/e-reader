//! e-reader application: user interface and platform code.

mod app;
mod browser_ui;
#[cfg(feature = "devtools")]
mod devtools;
mod library_ui;
mod logging;
mod models;
mod platform;
mod reader;
mod settings_ui;

slint::include_modules!();

/// Starts the desktop application and returns once its window is closed.
#[cfg(not(target_os = "android"))]
pub fn run() -> anyhow::Result<()> {
    logging::init();
    let launch = app::Launch::from_args(std::env::args_os().skip(1))?;
    app::run(launch)
}

/// Entry point of the Android application.
#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
fn android_main(app: slint::android::AndroidApp) {
    use slint::android::android_activity::{MainEvent, PollEvent};
    android_logger::init_once(
        android_logger::Config::default()
            .with_tag("e-reader")
            .with_max_level(log::LevelFilter::Info),
    );
    platform::android::init(&app);
    let listener = |event: &PollEvent<'_>| match event {
        PollEvent::Main(MainEvent::Pause | MainEvent::Stop) => app::on_background(),
        PollEvent::Main(MainEvent::LowMemory) => app::on_low_memory(),
        _ => {}
    };
    if let Err(err) = slint::android::init_with_event_listener(app, listener) {
        log::error!("cannot start the interface: {err}");
        return;
    }
    if let Err(err) = app::run(app::Launch { open: None }) {
        log::error!("{err:#}");
    }
}
