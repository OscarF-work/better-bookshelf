//! Tauri shell: exposes the library core to the web UI as commands.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use library_core::db::{BookQuery, MetadataPatch};
use library_core::import::{import_file, scan_folder, ImportOutcome};
use library_core::{Book, Library, ReadingProgress};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};

struct AppState {
    library: Mutex<Library>,
}

/// Errors cross the IPC boundary as plain strings.
type CmdResult<T> = Result<T, String>;

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

fn lock(state: &AppState) -> CmdResult<std::sync::MutexGuard<'_, Library>> {
    state
        .library
        .lock()
        .map_err(|_| "library lock poisoned".to_string())
}

#[derive(Serialize, Clone)]
struct ImportProgress {
    done: usize,
    total: usize,
    title: Option<String>,
}

#[derive(Serialize)]
struct LibraryInfo {
    root: String,
    extensions: Vec<&'static str>,
}

#[tauri::command]
fn library_info(state: State<AppState>) -> CmdResult<LibraryInfo> {
    let lib = lock(&state)?;
    Ok(LibraryInfo {
        root: lib.root().to_string_lossy().into_owned(),
        extensions: library_core::Format::import_extensions(),
    })
}

#[tauri::command]
fn list_books(state: State<AppState>, query: Option<BookQuery>) -> CmdResult<Vec<Book>> {
    lock(&state)?
        .list_books(&query.unwrap_or_default())
        .map_err(err)
}

#[tauri::command]
fn get_book(state: State<AppState>, id: i64) -> CmdResult<Book> {
    lock(&state)?.get_book(id).map_err(err)
}

#[tauri::command]
fn update_metadata(state: State<AppState>, id: i64, patch: MetadataPatch) -> CmdResult<Book> {
    lock(&state)?.update_metadata(id, &patch).map_err(err)
}

#[tauri::command]
fn delete_book(state: State<AppState>, id: i64) -> CmdResult<()> {
    lock(&state)?.delete_book(id).map_err(err)
}

#[tauri::command]
fn set_progress(state: State<AppState>, id: i64, progress: ReadingProgress) -> CmdResult<()> {
    lock(&state)?.set_progress(id, &progress).map_err(err)
}

#[tauri::command]
fn mark_opened(state: State<AppState>, id: i64) -> CmdResult<()> {
    lock(&state)?.mark_opened(id).map_err(err)
}

#[tauri::command]
fn all_tags(state: State<AppState>) -> CmdResult<Vec<(String, i64)>> {
    lock(&state)?.all_tags().map_err(err)
}

/// Import files and/or folders given as filesystem paths (desktop).
#[tauri::command]
async fn import_paths(app: AppHandle, paths: Vec<String>) -> CmdResult<Vec<ImportOutcome>> {
    tauri::async_runtime::spawn_blocking(move || {
        let mut files: Vec<PathBuf> = Vec::new();
        for p in paths.into_iter().map(PathBuf::from) {
            if p.is_dir() {
                files.extend(scan_folder(&p));
            } else {
                files.push(p);
            }
        }
        run_import(&app, &files)
    })
    .await
    .map_err(err)?
}

/// Import a file the platform only exposes as a URI (Android content:// URIs
/// from the file picker). Rust copies it through the fs plugin, so the book's
/// bytes never cross the IPC bridge (as a JSON number array they would take
/// several times the file size in webview memory). `name` is the display
/// name the UI derived from the URI; it only feeds the temp file name.
#[tauri::command]
async fn import_uri(app: AppHandle, uri: String, name: String) -> CmdResult<ImportOutcome> {
    use tauri_plugin_fs::{FilePath, FsExt, OpenOptions};
    if !uri.starts_with("content://") {
        return Err(format!("not a content URI: {uri}"));
    }
    tauri::async_runtime::spawn_blocking(move || {
        // A fresh directory per call so concurrent imports of same-named files don't collide.
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let dir = app
            .path()
            .app_cache_dir()
            .map_err(err)?
            .join("import")
            .join(format!(
                "{}-{}",
                std::process::id(),
                COUNTER.fetch_add(1, Ordering::Relaxed)
            ));
        std::fs::create_dir_all(&dir).map_err(err)?;
        let tmp = dir.join(temp_file_name(&name));
        let copy = || -> std::io::Result<()> {
            let path: FilePath = uri.parse().map_err(std::io::Error::other)?;
            let mut opts = OpenOptions::new();
            opts.read(true);
            let mut src = app.fs().open(path, opts)?;
            let mut dst = std::fs::File::create(&tmp)?;
            std::io::copy(&mut src, &mut dst)?;
            Ok(())
        };
        let result = copy()
            .map_err(err)
            .and_then(|()| run_import(&app, std::slice::from_ref(&tmp)));
        let _ = std::fs::remove_dir_all(&dir);
        result?.pop().ok_or_else(|| "nothing imported".to_string())
    })
    .await
    .map_err(err)?
}

/// Sanitize the stem and extension separately, so truncating a long name
/// can't cut off the extension that format detection relies on.
fn temp_file_name(name: &str) -> String {
    use library_core::db::sanitize_filename;
    let lower = name.to_ascii_lowercase();
    let (stem, ext) = if lower.ends_with(".fb2.zip") {
        (&name[..name.len() - ".fb2.zip".len()], "fb2.zip")
    } else {
        match name.rsplit_once('.') {
            Some((s, e))
                if !e.is_empty()
                    && e.len() <= 8
                    && e.bytes().all(|b| b.is_ascii_alphanumeric()) =>
            {
                (s, e)
            }
            _ => (name, ""),
        }
    };
    let stem = sanitize_filename(stem);
    if ext.is_empty() {
        stem
    } else {
        format!("{stem}.{}", ext.to_ascii_lowercase())
    }
}

fn run_import(app: &AppHandle, files: &[PathBuf]) -> CmdResult<Vec<ImportOutcome>> {
    let state = app.state::<AppState>();
    let total = files.len();
    let mut out = Vec::with_capacity(total);
    for (i, f) in files.iter().enumerate() {
        // Lock per file, not for the whole batch: synchronous commands run on
        // the main thread and would freeze the UI while waiting for the lock.
        let o = import_file(&mut *lock(&state)?, f);
        let title = match &o {
            ImportOutcome::Added { book } => Some(book.title.clone()),
            _ => None,
        };
        let _ = app.emit(
            "import-progress",
            ImportProgress {
                done: i + 1,
                total,
                title,
            },
        );
        out.push(o);
    }
    Ok(out)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_fs::init())
        .setup(|app| {
            let root = app.path().app_data_dir()?.join("Library");
            let library = Library::open(&root)?;
            // Let the webview load book files and covers from the library folder.
            app.asset_protocol_scope().allow_directory(&root, true)?;
            app.manage(AppState {
                library: Mutex::new(library),
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            library_info,
            list_books,
            get_book,
            update_metadata,
            delete_book,
            set_progress,
            mark_opened,
            all_tags,
            import_paths,
            import_uri,
        ])
        .run(tauri::generate_context!())
        .expect("error while running the application");
}
