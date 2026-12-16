//! Sync settings and runs. The engine lives in `library_core::sync`; this
//! keeps the connection details (outside the library folder) and runs syncs
//! off the UI thread, one at a time.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use library_core::sync::{
    self as engine, Device, FilesReport, FolderTransport, GDriveTransport, SyncReport, Transport,
    WebDavTransport,
};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State};

use crate::{err, lock, AppState, CmdResult};

/// Where sync files go. Saved in the app's config folder, not the library
/// folder, so copying a library to another computer doesn't copy the login.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Connection {
    #[default]
    None,
    Webdav {
        url: String,
        user: String,
        password: String,
    },
    /// A folder another program keeps in sync (desktop only).
    Folder { path: String },
    /// The app's hidden folder in the reader's Google Drive.
    Gdrive { refresh_token: String },
}

/// What `sync.json` holds.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Saved {
    #[serde(flatten)]
    connection: Connection,
    /// Also sync book files.
    #[serde(default)]
    books: bool,
}

#[derive(Default)]
pub struct SyncState {
    config: Mutex<Saved>,
    /// Held for the whole of a run: only one sync at a time.
    running: Mutex<()>,
    last_error: Mutex<Option<String>>,
    path: PathBuf,
}

impl SyncState {
    pub fn load(app: &AppHandle) -> Self {
        let path = app
            .path()
            .app_config_dir()
            .map(|d| d.join("sync.json"))
            .unwrap_or_else(|_| PathBuf::from("sync.json"));
        let config = std::fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        SyncState {
            config: Mutex::new(config),
            running: Mutex::new(()),
            last_error: Mutex::new(None),
            path,
        }
    }

    fn save(&self, c: &Saved) -> CmdResult<()> {
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir).map_err(err)?;
        }
        let text = serde_json::to_string_pretty(c).map_err(err)?;
        let tmp = self.path.with_extension("json.tmp");
        write_private(&tmp, &text).map_err(err)?;
        std::fs::rename(&tmp, &self.path).map_err(err)?;
        *self.config.lock().map_err(err)? = c.clone();
        Ok(())
    }

    fn connection(&self) -> CmdResult<Connection> {
        Ok(self.config.lock().map_err(err)?.connection.clone())
    }

    fn books(&self) -> CmdResult<bool> {
        Ok(self.config.lock().map_err(err)?.books)
    }
}

/// The password is in this file: only the user may read it.
fn write_private(path: &Path, text: &str) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)?;
        f.write_all(text.as_bytes())
    }
    #[cfg(not(unix))]
    {
        std::fs::write(path, text)
    }
}

fn transport(c: &Connection) -> CmdResult<Option<Box<dyn Transport>>> {
    Ok(match c {
        Connection::None => None,
        Connection::Webdav {
            url,
            user,
            password,
        } => Some(Box::new(
            WebDavTransport::new(url, user, password).map_err(err)?,
        )),
        Connection::Folder { path } => Some(Box::new(FolderTransport::new(path))),
        Connection::Gdrive { refresh_token } => {
            let client = engine::gdrive::Client::built_in()
                .ok_or("this build of Better Bookshelf can't use Google Drive")?;
            Some(Box::new(GDriveTransport::new(client, refresh_token)))
        }
    })
}

/// What the settings screen shows. Never includes the password.
#[derive(Serialize)]
pub struct Status {
    kind: &'static str,
    /// Server address or folder path.
    target: Option<String>,
    user: Option<String>,
    device_name: String,
    devices: Vec<Device>,
    last_sync: Option<String>,
    last_error: Option<String>,
    running: bool,
    /// Book files are synced too.
    books: bool,
    /// Folder sync is offered on desktop only (Android can't keep a cloud
    /// folder on disk).
    folder_supported: bool,
    /// This build has a Google sign-in client.
    gdrive_supported: bool,
}

fn status(app: &AppHandle) -> CmdResult<Status> {
    let st = app.state::<SyncState>();
    let state = app.state::<AppState>();
    let c = st.connection()?;
    let lib = lock(&state)?;
    let (kind, target, user) = match &c {
        Connection::None => ("none", None, None),
        Connection::Webdav { url, user, .. } => ("webdav", Some(url.clone()), Some(user.clone())),
        Connection::Folder { path } => ("folder", Some(path.clone()), None),
        Connection::Gdrive { .. } => ("gdrive", None, None),
    };
    let running = st.running.try_lock().is_err();
    let last_error = st.last_error.lock().map_err(err)?.clone();
    Ok(Status {
        kind,
        target,
        user,
        device_name: lib.sync_device_name().map_err(err)?,
        devices: lib.sync_devices().map_err(err)?,
        last_sync: engine::last_sync(&lib).map_err(err)?,
        last_error,
        running,
        books: st.books()?,
        folder_supported: cfg!(desktop),
        gdrive_supported: engine::gdrive::Client::built_in().is_some(),
    })
}

#[tauri::command]
pub fn sync_status(app: AppHandle) -> CmdResult<Status> {
    status(&app)
}

#[tauri::command]
pub fn sync_set_device_name(state: State<AppState>, name: String) -> CmdResult<()> {
    lock(&state)?.set_sync_device_name(&name).map_err(err)
}

/// Check the connection works, save it and start over with a fresh sync
/// state (a different account must not inherit the old one's knowledge).
async fn connect(app: AppHandle, c: Connection, device_name: String) -> CmdResult<Status> {
    let app2 = app.clone();
    tauri::async_runtime::spawn_blocking(move || -> CmdResult<()> {
        let t = transport(&c)?.ok_or("nothing to connect to")?;
        if let Connection::Webdav {
            url,
            user,
            password,
        } = &c
        {
            WebDavTransport::new(url, user, password)
                .and_then(|w| w.check())
                .map_err(err)?;
        } else {
            t.list(engine::DEVICES_DIR).map_err(err)?;
        }
        let st = app2.state::<SyncState>();
        let state = app2.state::<AppState>();
        {
            let lib = lock(&state)?;
            lib.set_sync_device_name(&device_name).map_err(err)?;
            lib.reset_sync().map_err(err)?;
        }
        let books = st.books()?;
        st.save(&Saved {
            connection: c,
            books,
        })?;
        *st.last_error.lock().map_err(err)? = None;
        Ok(())
    })
    .await
    .map_err(err)??;
    status(&app)
}

#[tauri::command]
pub async fn sync_connect_webdav(
    app: AppHandle,
    url: String,
    user: String,
    password: String,
    device_name: String,
) -> CmdResult<Status> {
    connect(
        app,
        Connection::Webdav {
            url: url.trim().to_string(),
            user: user.trim().to_string(),
            password,
        },
        device_name,
    )
    .await
}

#[tauri::command]
pub async fn sync_connect_folder(
    app: AppHandle,
    path: String,
    device_name: String,
) -> CmdResult<Status> {
    if !cfg!(desktop) {
        return Err("folder sync is only available on computers".into());
    }
    let p = PathBuf::from(&path);
    if !p.is_dir() {
        return Err("that folder doesn't exist".into());
    }
    // A sub-folder keeps our files apart from the reader's own.
    let path = p.join("Better Bookshelf").to_string_lossy().into_owned();
    connect(app, Connection::Folder { path }, device_name).await
}

/// Sign in with Google in the browser, then connect to Drive's app folder.
#[tauri::command]
pub async fn sync_connect_gdrive(app: AppHandle, device_name: String) -> CmdResult<Status> {
    use tauri_plugin_opener::OpenerExt;
    let client = engine::gdrive::Client::built_in()
        .ok_or("this build of Better Bookshelf can't use Google Drive")?;
    let sign_in = engine::gdrive::SignIn::start(client).map_err(err)?;
    app.opener()
        .open_url(sign_in.url.as_str(), None::<&str>)
        .map_err(err)?;
    let refresh_token = tauri::async_runtime::spawn_blocking(move || {
        sign_in.finish(std::time::Duration::from_secs(5 * 60))
    })
    .await
    .map_err(err)?
    .map_err(err)?;
    connect(app, Connection::Gdrive { refresh_token }, device_name).await
}

#[tauri::command]
pub fn sync_disconnect(app: AppHandle) -> CmdResult<Status> {
    let st = app.state::<SyncState>();
    let books = st.books()?;
    st.save(&Saved {
        connection: Connection::None,
        books,
    })?;
    *st.last_error.lock().map_err(err)? = None;
    status(&app)
}

#[tauri::command]
pub fn sync_set_books(app: AppHandle, on: bool) -> CmdResult<Status> {
    let st = app.state::<SyncState>();
    let connection = st.connection()?;
    st.save(&Saved {
        connection,
        books: on,
    })?;
    status(&app)
}

/// A run's report, plus what book file sync did when it's on.
#[derive(Serialize, Clone)]
pub struct RunReport {
    #[serde(flatten)]
    report: SyncReport,
    files: Option<FilesReport>,
}

/// Run a sync now. Returns `None` when sync is off or a run is already going.
/// Emits `sync-done` with the report (or `sync-error`) either way, so any
/// part of the UI can react.
#[tauri::command]
pub async fn sync_now(app: AppHandle) -> CmdResult<Option<RunReport>> {
    tauri::async_runtime::spawn_blocking(move || run(&app))
        .await
        .map_err(err)?
}

fn run(app: &AppHandle) -> CmdResult<Option<RunReport>> {
    let st = app.state::<SyncState>();
    let Ok(_guard) = st.running.try_lock() else {
        return Ok(None);
    };
    let Some(t) = transport(&st.connection()?)? else {
        return Ok(None);
    };
    let _ = app.emit("sync-started", ());
    let state = app.state::<AppState>();
    let result = engine::sync(&state.library, t.as_ref()).and_then(|report| {
        if !st.books().unwrap_or(false) {
            return Ok(RunReport {
                report,
                files: None,
            });
        }
        let tmp = app
            .path()
            .app_cache_dir()
            .map(|d| d.join("sync-download"))
            .map_err(|e| library_core::Error::Invalid(e.to_string()))?;
        let files = engine::sync_files(&state.library, t.as_ref(), &tmp, |p| {
            let _ = app.emit("sync-files", &p);
        })?;
        let mut report = report;
        if files.downloaded > 0 {
            // Downloaded books pick up their place, notes and shelves.
            let again = engine::sync(&state.library, t.as_ref())?;
            report.received += again.received;
            report.uploaded |= again.uploaded;
        }
        Ok(RunReport {
            report,
            files: Some(files),
        })
    });
    match result {
        Ok(report) => {
            *st.last_error.lock().map_err(err)? = None;
            let _ = app.emit("sync-done", &report);
            Ok(Some(report))
        }
        Err(e) => {
            let msg = e.to_string();
            tracing::warn!("sync failed: {msg}");
            *st.last_error.lock().map_err(err)? = Some(msg.clone());
            let _ = app.emit("sync-error", &msg);
            Err(msg)
        }
    }
}
