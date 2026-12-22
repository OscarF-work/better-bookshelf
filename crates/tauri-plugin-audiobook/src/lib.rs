//! Background audiobook playback for the Android app.
//!
//! The work is done by a Media3 service in Kotlin, under `android/`. This crate
//! gives the page its commands (`plugin:audiobook|load` and so on) and passes
//! them on. On every other platform the commands exist but return
//! `"unsupported"`, because the webview plays the audio there.

use tauri::plugin::{Builder, TauriPlugin};
use tauri::{Manager, Runtime};

mod commands;
mod error;
mod models;
#[cfg_attr(target_os = "android", path = "android.rs")]
#[cfg_attr(not(target_os = "android"), path = "unsupported.rs")]
mod platform;

pub use error::{Error, Result};
pub use models::*;

pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("audiobook")
        .invoke_handler(tauri::generate_handler![
            commands::load,
            commands::play,
            commands::pause,
            commands::stop,
            commands::seek,
            commands::set_speed,
            commands::set_sleep,
            commands::get_state,
            commands::saved_positions,
            commands::clear_saved,
        ])
        .setup(|app, api| {
            app.manage(platform::Bridge::new(app, api)?);
            Ok(())
        })
        .build()
}
