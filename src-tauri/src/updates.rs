//! In-app updates.
//!
//! Every release carries a `latest.json` manifest (written by
//! `scripts/publish-release.mjs`), and GitHub serves the newest published
//! release's copy at a fixed URL.
//!
//! - Desktop: the Tauri updater plugin reads that manifest, downloads the
//!   installer for this platform, checks its signature against the public key
//!   in `tauri.conf.json`, and installs it over the running app.
//! - Android: the plugin doesn't exist there. The app reads the same manifest
//!   and, when it names a newer version, opens that release's APK in the
//!   browser. Android installs it over the existing app (keeping the library)
//!   only if it is signed with the same key as the installed copy.

use serde::Serialize;

/// The manifest of the newest published release.
pub const MANIFEST_URL: &str =
    "https://github.com/oscarf-work/better-bookshelf/releases/latest/download/latest.json";

#[derive(Serialize, Clone)]
pub struct UpdateInfo {
    pub version: String,
    pub current_version: String,
    pub notes: Option<String>,
    /// Desktop downloads and installs in place; Android hands off to the
    /// browser, so the UI words the button differently.
    pub in_place: bool,
}

type CmdResult<T> = Result<T, String>;

#[cfg(desktop)]
mod imp {
    use super::{CmdResult, UpdateInfo, MANIFEST_URL};
    use serde::Serialize;
    use std::sync::Mutex;
    use tauri::{AppHandle, Emitter, State};
    use tauri_plugin_updater::{Update, UpdaterExt};

    /// The update found by the last check, kept for `update_install`.
    #[derive(Default)]
    pub struct PendingUpdate(Mutex<Option<Update>>);

    #[derive(Serialize, Clone)]
    struct Progress {
        downloaded: u64,
        total: Option<u64>,
    }

    pub fn init<R: tauri::Runtime>(builder: tauri::Builder<R>) -> tauri::Builder<R> {
        builder
            .plugin(tauri_plugin_updater::Builder::new().build())
            .manage(PendingUpdate::default())
    }

    #[tauri::command]
    pub async fn update_check(
        app: AppHandle,
        pending: State<'_, PendingUpdate>,
    ) -> CmdResult<Option<UpdateInfo>> {
        let url = MANIFEST_URL.parse().map_err(|e| format!("{e}"))?;
        let update = app
            .updater_builder()
            .endpoints(vec![url])
            .map_err(|e| e.to_string())?
            .build()
            .map_err(|e| e.to_string())?
            .check()
            .await
            .map_err(|e| e.to_string())?;
        let info = update.as_ref().map(|u| UpdateInfo {
            version: u.version.clone(),
            current_version: u.current_version.clone(),
            notes: u.body.clone(),
            in_place: true,
        });
        *pending.0.lock().map_err(|_| "update lock poisoned")? = update;
        Ok(info)
    }

    /// Download, verify and install the update found by `update_check`, then
    /// restart. On Windows the installer closes the app itself and starts the
    /// new version when it's done, so this doesn't return there.
    #[tauri::command]
    pub async fn update_install(
        app: AppHandle,
        pending: State<'_, PendingUpdate>,
    ) -> CmdResult<()> {
        let update = pending
            .0
            .lock()
            .map_err(|_| "update lock poisoned")?
            .clone()
            .ok_or("no update to install; check for updates first")?;
        let mut downloaded = 0u64;
        let emitter = app.clone();
        update
            .download_and_install(
                move |chunk, total| {
                    downloaded += chunk as u64;
                    let _ = emitter.emit("update-progress", Progress { downloaded, total });
                },
                || {},
            )
            .await
            .map_err(|e| e.to_string())?;
        tracing::info!("update to {} installed; restarting", update.version);
        app.restart()
    }
}

#[cfg(mobile)]
mod imp {
    use super::{CmdResult, UpdateInfo, MANIFEST_URL};
    use std::sync::Mutex;
    use tauri::{AppHandle, State};
    use tauri_plugin_opener::OpenerExt;

    /// APK link of the newer release found by the last check.
    #[derive(Default)]
    pub struct PendingUpdate(Mutex<Option<String>>);

    pub fn init<R: tauri::Runtime>(builder: tauri::Builder<R>) -> tauri::Builder<R> {
        builder
            .plugin(tauri_plugin_opener::init())
            .manage(PendingUpdate::default())
    }

    #[derive(serde::Deserialize)]
    struct Manifest {
        version: String,
        notes: Option<String>,
    }

    #[tauri::command]
    pub async fn update_check(
        app: AppHandle,
        pending: State<'_, PendingUpdate>,
    ) -> CmdResult<Option<UpdateInfo>> {
        let current = app.package_info().version.clone();
        let manifest: Manifest = tauri::async_runtime::spawn_blocking(|| {
            ureq::get(MANIFEST_URL)
                .timeout(std::time::Duration::from_secs(20))
                .call()
                .map_err(|e| e.to_string())?
                .into_json::<Manifest>()
                .map_err(|e| e.to_string())
        })
        .await
        .map_err(|e| e.to_string())??;
        let latest = super::parse_version(&manifest.version)?;
        let info = (latest > current).then(|| UpdateInfo {
            version: latest.to_string(),
            current_version: current.to_string(),
            notes: manifest.notes,
            in_place: false,
        });
        *pending.0.lock().map_err(|_| "update lock poisoned")? =
            info.as_ref().map(|i| super::apk_url(&i.version));
        Ok(info)
    }

    /// Open the new APK in the browser; Android takes it from there.
    #[tauri::command]
    pub async fn update_install(
        app: AppHandle,
        pending: State<'_, PendingUpdate>,
    ) -> CmdResult<()> {
        let url = pending
            .0
            .lock()
            .map_err(|_| "update lock poisoned")?
            .clone()
            .ok_or("no update to install; check for updates first")?;
        app.opener()
            .open_url(url, None::<&str>)
            .map_err(|e| e.to_string())
    }
}

// A glob, so the hidden items `#[tauri::command]` generates come along too.
pub use imp::*;

/// Parse a manifest version (`1.2.3` or `v1.2.3`).
#[cfg_attr(desktop, allow(dead_code))]
fn parse_version(v: &str) -> CmdResult<semver::Version> {
    semver::Version::parse(v.trim().trim_start_matches('v'))
        .map_err(|e| format!("bad version {v:?} in the update manifest: {e}"))
}

/// The APK the release workflow attaches for `version`. Built here from the
/// version alone, never taken from the manifest, so the app only ever opens
/// this repository's own release downloads.
#[cfg_attr(desktop, allow(dead_code))]
fn apk_url(version: &str) -> String {
    format!(
        "https://github.com/oscarf-work/better-bookshelf/releases/download/v{version}/Better-Bookshelf_{version}_android.apk"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_manifest_versions() {
        assert_eq!(
            parse_version("0.2.0").unwrap(),
            semver::Version::new(0, 2, 0)
        );
        assert_eq!(
            parse_version("v1.10.3").unwrap(),
            semver::Version::new(1, 10, 3)
        );
        assert!(parse_version("1.2.3-beta.1").unwrap() < semver::Version::new(1, 2, 3));
        assert!(parse_version("latest").is_err());
    }

    #[test]
    fn apk_url_matches_release_asset_name() {
        // Must match the "Collect APK" step in .github/workflows/release.yml.
        assert_eq!(
            apk_url("0.2.0"),
            "https://github.com/oscarf-work/better-bookshelf/releases/download/v0.2.0/Better-Bookshelf_0.2.0_android.apk"
        );
    }
}
