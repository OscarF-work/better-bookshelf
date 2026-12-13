//! Tauri shell: exposes the library core to the web UI as commands.

use std::path::PathBuf;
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

/// Import a file whose bytes the UI read itself (Android content:// URIs).
#[tauri::command]
async fn import_bytes(app: AppHandle, name: String, bytes: Vec<u8>) -> CmdResult<ImportOutcome> {
    tauri::async_runtime::spawn_blocking(move || {
        let dir = app.path().app_cache_dir().map_err(err)?.join("import");
        std::fs::create_dir_all(&dir).map_err(err)?;
        let safe = library_core::db::sanitize_filename(&name);
        let tmp = dir.join(safe);
        std::fs::write(&tmp, &bytes).map_err(err)?;
        let mut out = run_import(&app, std::slice::from_ref(&tmp))?;
        let _ = std::fs::remove_file(&tmp);
        out.pop().ok_or_else(|| "nothing imported".to_string())
    })
    .await
    .map_err(err)?
}

fn run_import(app: &AppHandle, files: &[PathBuf]) -> CmdResult<Vec<ImportOutcome>> {
    let state = app.state::<AppState>();
    let mut lib = lock(&state)?;
    let total = files.len();
    let mut out = Vec::with_capacity(total);
    for (i, f) in files.iter().enumerate() {
        let o = import_file(&mut lib, f);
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
            import_bytes,
        ])
        .run(tauri::generate_context!())
        .expect("error while running the application");
}
