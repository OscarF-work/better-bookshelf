//! Tauri shell: exposes the library core to the web UI as commands.

mod sync;
mod updates;

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use library_core::db::{BookQuery, MetadataPatch};
use library_core::import::{import_file, scan_folder, ImportOutcome};
use library_core::sources::{Feed, SourceInfo, SourceRegistry};
use library_core::{
    Annotation, AnnotationInput, Book, Library, ReadingProgress, SeriesAssign, Shelf,
};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};

struct AppState {
    library: Mutex<Library>,
    /// Book opened from the command line / a file association, waiting for
    /// the UI to pick it up with `take_pending_open`.
    pending_open: Mutex<Option<i64>>,
    sources: SourceRegistry,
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

#[tauri::command]
fn shelves_list(state: State<AppState>) -> CmdResult<Vec<Shelf>> {
    lock(&state)?.shelves().map_err(err)
}

#[tauri::command]
fn shelf_create(
    state: State<AppState>,
    name: String,
    color: Option<String>,
    parent: Option<i64>,
) -> CmdResult<Shelf> {
    lock(&state)?
        .create_shelf(&name, color.as_deref(), parent)
        .map_err(err)
}

#[tauri::command]
fn shelf_place(
    state: State<AppState>,
    id: i64,
    parent: Option<i64>,
    before: Option<i64>,
) -> CmdResult<Vec<Shelf>> {
    lock(&state)?.place_shelf(id, parent, before).map_err(err)
}

#[tauri::command]
fn books_set_series(state: State<AppState>, entries: Vec<SeriesAssign>) -> CmdResult<usize> {
    lock(&state)?.set_series(&entries).map_err(err)
}

#[tauri::command]
fn shelf_rename(state: State<AppState>, id: i64, name: String) -> CmdResult<Shelf> {
    lock(&state)?.rename_shelf(id, &name).map_err(err)
}

#[tauri::command]
fn shelf_set_color(state: State<AppState>, id: i64, color: Option<String>) -> CmdResult<Shelf> {
    lock(&state)?
        .set_shelf_color(id, color.as_deref())
        .map_err(err)
}

#[tauri::command]
fn shelf_delete(state: State<AppState>, id: i64) -> CmdResult<()> {
    lock(&state)?.delete_shelf(id).map_err(err)
}

#[tauri::command]
fn shelves_reorder(state: State<AppState>, ids: Vec<i64>) -> CmdResult<Vec<Shelf>> {
    lock(&state)?.reorder_shelves(&ids).map_err(err)
}

#[tauri::command]
fn shelf_add_books(state: State<AppState>, shelf_id: i64, book_ids: Vec<i64>) -> CmdResult<usize> {
    lock(&state)?.add_to_shelf(shelf_id, &book_ids).map_err(err)
}

#[tauri::command]
fn shelf_remove_books(
    state: State<AppState>,
    shelf_id: i64,
    book_ids: Vec<i64>,
) -> CmdResult<usize> {
    lock(&state)?
        .remove_from_shelf(shelf_id, &book_ids)
        .map_err(err)
}

#[tauri::command]
fn shelf_move_books(
    state: State<AppState>,
    from: i64,
    to: i64,
    book_ids: Vec<i64>,
) -> CmdResult<usize> {
    lock(&state)?
        .move_to_shelf(from, to, &book_ids)
        .map_err(err)
}

#[tauri::command]
fn books_set_hidden(state: State<AppState>, book_ids: Vec<i64>, hidden: bool) -> CmdResult<usize> {
    lock(&state)?.set_hidden(&book_ids, hidden).map_err(err)
}

#[tauri::command]
fn books_set_finished(
    state: State<AppState>,
    book_ids: Vec<i64>,
    finished: bool,
) -> CmdResult<usize> {
    lock(&state)?.set_finished(&book_ids, finished).map_err(err)
}

#[tauri::command]
fn books_add_tag(state: State<AppState>, book_ids: Vec<i64>, tag: String) -> CmdResult<usize> {
    lock(&state)?.add_tag(&book_ids, &tag).map_err(err)
}

#[tauri::command]
fn books_remove_tag(state: State<AppState>, book_ids: Vec<i64>, tag: String) -> CmdResult<usize> {
    lock(&state)?.remove_tag(&book_ids, &tag).map_err(err)
}

/// Delete books and their files; returns the ones that failed, with why.
#[tauri::command]
fn books_delete(state: State<AppState>, book_ids: Vec<i64>) -> CmdResult<Vec<(i64, String)>> {
    Ok(lock(&state)?.delete_books(&book_ids))
}

#[tauri::command]
fn annotations_list(state: State<AppState>, book_id: i64) -> CmdResult<Vec<Annotation>> {
    lock(&state)?.annotations(book_id).map_err(err)
}

#[tauri::command]
fn annotation_save(
    state: State<AppState>,
    book_id: i64,
    annotation: AnnotationInput,
) -> CmdResult<Annotation> {
    lock(&state)?
        .save_annotation(book_id, &annotation)
        .map_err(err)
}

#[tauri::command]
fn annotation_delete(state: State<AppState>, book_id: i64, id: i64) -> CmdResult<()> {
    lock(&state)?.delete_annotation(book_id, id).map_err(err)
}

/// Write the reader's Markdown export of a book's annotations. Only `.md`
/// and `.txt` files, so this can't be used to drop other kinds of file.
#[tauri::command]
fn export_text(path: String, contents: String) -> CmdResult<()> {
    let p = PathBuf::from(&path);
    let ext = p
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    if !matches!(ext.as_deref(), Some("md" | "markdown" | "txt")) {
        return Err("exports can only be saved as .md or .txt files".into());
    }
    std::fs::write(&p, contents).map_err(err)
}

#[tauri::command]
async fn lookup(query: String, lang: Option<String>) -> CmdResult<library_core::lookup::Lookup> {
    tauri::async_runtime::spawn_blocking(move || {
        library_core::lookup::lookup(&query, lang.as_deref()).map_err(err)
    })
    .await
    .map_err(err)?
}

/// Open a Wikipedia or Wiktionary page from a lookup in the browser. Nothing
/// else: the reader shows book content, which must not open arbitrary links.
#[tauri::command]
fn open_reference_page(app: AppHandle, url: String) -> CmdResult<()> {
    use tauri_plugin_opener::OpenerExt;
    let u = tauri::Url::parse(&url).map_err(err)?;
    let host = u.host_str().unwrap_or_default();
    let ok = u.scheme() == "https"
        && (host == "en.wiktionary.org"
            || (host.ends_with(".wikipedia.org")
                && host.split('.').count() == 3
                && host.split('.').next().is_some_and(|l| {
                    (2..=3).contains(&l.len()) && l.chars().all(|c| c.is_ascii_lowercase())
                })));
    if !ok {
        return Err("only Wikipedia and Wiktionary pages can be opened from here".into());
    }
    app.opener().open_url(u.as_str(), None::<&str>).map_err(err)
}

/// Return (and clear) the book the app was launched to open, if any.
#[tauri::command]
fn take_pending_open(state: State<AppState>) -> Option<i64> {
    state.pending_open.lock().ok().and_then(|mut p| p.take())
}

/// Import files passed on the command line (file associations on Windows and
/// Linux) and ask the UI to open the first one.
#[cfg(desktop)]
fn open_launch_files(app: &AppHandle) {
    let files: Vec<PathBuf> = std::env::args_os()
        .skip(1)
        .map(PathBuf::from)
        .filter(|p| p.is_file())
        .collect();
    if files.is_empty() {
        return;
    }
    let app = app.clone();
    std::thread::spawn(move || {
        let outcomes = match run_import(&app, &files) {
            Ok(o) => o,
            Err(e) => {
                tracing::warn!("importing launch files failed: {e}");
                return;
            }
        };
        let id = outcomes.iter().find_map(|o| match o {
            ImportOutcome::Added { book } => Some(book.id),
            ImportOutcome::Duplicate { existing_id, .. } => Some(*existing_id),
            ImportOutcome::Failed { path, error } => {
                tracing::warn!("could not open {path}: {error}");
                None
            }
        });
        if let Some(id) = id {
            if let Ok(mut p) = app.state::<AppState>().pending_open.lock() {
                *p = Some(id);
            }
            let _ = app.emit("open-book", id);
        }
    });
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
            const MAX: u64 = 1024 * 1024 * 1024;
            use std::io::Read;
            let n = std::io::copy(&mut src.by_ref().take(MAX + 1), &mut dst)?;
            if n > MAX {
                return Err(std::io::Error::other("the file is larger than 1 GB"));
            }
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

// ---------- Book sources ----------

fn fresh_temp_dir(app: &AppHandle, kind: &str) -> CmdResult<PathBuf> {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let dir = app
        .path()
        .app_cache_dir()
        .map_err(err)?
        .join(kind)
        .join(format!(
            "{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
    std::fs::create_dir_all(&dir).map_err(err)?;
    Ok(dir)
}

#[tauri::command]
fn sources_list(state: State<AppState>) -> Vec<SourceInfo> {
    state.sources.list()
}

#[tauri::command]
fn source_save_settings(
    state: State<AppState>,
    id: String,
    values: std::collections::BTreeMap<String, Option<String>>,
) -> CmdResult<SourceInfo> {
    state.sources.save_settings(&id, values).map_err(err)
}

#[tauri::command]
fn source_add_catalog(
    state: State<AppState>,
    name: String,
    url: String,
    username: Option<String>,
    password: Option<String>,
) -> CmdResult<SourceInfo> {
    state
        .sources
        .add_catalog(
            &name,
            &url,
            username.as_deref().unwrap_or(""),
            password.as_deref().unwrap_or(""),
        )
        .map_err(err)
}

/// Install an extension from a manifest file the user picked.
#[tauri::command]
async fn source_install(app: AppHandle, path: String) -> CmdResult<SourceInfo> {
    tauri::async_runtime::spawn_blocking(move || {
        let text = if path.starts_with("content://") {
            use std::io::Read;
            use tauri_plugin_fs::{FilePath, FsExt, OpenOptions};
            let fp: FilePath = path.parse().map_err(err)?;
            let mut opts = OpenOptions::new();
            opts.read(true);
            let mut f = app.fs().open(fp, opts).map_err(err)?;
            let mut s = String::new();
            f.by_ref()
                .take(256 * 1024)
                .read_to_string(&mut s)
                .map_err(err)?;
            s
        } else {
            use std::io::Read;
            let mut s = String::new();
            std::fs::File::open(&path)
                .map_err(err)?
                .take(256 * 1024 + 1)
                .read_to_string(&mut s)
                .map_err(err)?;
            if s.len() > 256 * 1024 {
                return Err("that file is too large to be a source extension".to_string());
            }
            s
        };
        app.state::<AppState>().sources.install(&text).map_err(err)
    })
    .await
    .map_err(err)?
}

#[tauri::command]
fn source_remove(state: State<AppState>, id: String) -> CmdResult<()> {
    state.sources.remove(&id).map_err(err)
}

#[tauri::command]
async fn source_browse(app: AppHandle, id: String, url: Option<String>) -> CmdResult<Feed> {
    tauri::async_runtime::spawn_blocking(move || {
        app.state::<AppState>()
            .sources
            .browse(&id, url.as_deref())
            .map_err(err)
    })
    .await
    .map_err(err)?
}

#[tauri::command]
async fn source_search(app: AppHandle, id: String, query: String) -> CmdResult<Feed> {
    tauri::async_runtime::spawn_blocking(move || {
        app.state::<AppState>()
            .sources
            .search(&id, &query)
            .map_err(err)
    })
    .await
    .map_err(err)?
}

/// Fetch a catalog thumbnail natively (same network rules as the catalog).
#[tauri::command]
async fn source_thumbnail(app: AppHandle, id: String, url: String) -> CmdResult<String> {
    tauri::async_runtime::spawn_blocking(move || {
        app.state::<AppState>()
            .sources
            .thumbnail(&id, &url)
            .map_err(err)
    })
    .await
    .map_err(err)?
}

/// Download a book from a source and add it to the library.
#[tauri::command]
async fn source_download(
    app: AppHandle,
    id: String,
    url: String,
    title: String,
    mime: String,
) -> CmdResult<ImportOutcome> {
    tauri::async_runtime::spawn_blocking(move || {
        let dir = fresh_temp_dir(&app, "downloads")?;
        let result = app
            .state::<AppState>()
            .sources
            .download(&id, &url, &title, &mime, &dir)
            .map_err(err)
            .and_then(|path| run_import(&app, std::slice::from_ref(&path)));
        let _ = std::fs::remove_dir_all(&dir);
        result?.pop().ok_or_else(|| "nothing imported".to_string())
    })
    .await
    .map_err(err)?
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    updates::init(tauri::Builder::default())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_fs::init())
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            let root = app.path().app_data_dir()?.join("Library");
            let library = Library::open(&root)?;
            // Let the webview load book files and covers, but nothing else in
            // the library folder (library.db must not be served).
            let scope = app.asset_protocol_scope();
            scope.allow_directory(library.books_dir(), true)?;
            scope.allow_directory(library.covers_dir(), true)?;
            let sources = SourceRegistry::open(library.root())?;
            app.manage(AppState {
                library: Mutex::new(library),
                pending_open: Mutex::new(None),
                sources,
            });
            app.manage(sync::SyncState::load(app.handle()));
            #[cfg(desktop)]
            open_launch_files(app.handle());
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
            shelves_list,
            shelf_create,
            shelf_place,
            books_set_series,
            shelf_rename,
            shelf_set_color,
            shelf_delete,
            shelves_reorder,
            shelf_add_books,
            shelf_remove_books,
            shelf_move_books,
            books_set_hidden,
            books_set_finished,
            books_add_tag,
            books_remove_tag,
            books_delete,
            import_paths,
            import_uri,
            sources_list,
            source_save_settings,
            source_add_catalog,
            source_install,
            source_remove,
            source_browse,
            source_search,
            source_download,
            source_thumbnail,
            take_pending_open,
            annotations_list,
            annotation_save,
            annotation_delete,
            export_text,
            lookup,
            open_reference_page,
            sync::sync_status,
            sync::sync_set_device_name,
            sync::sync_connect_webdav,
            sync::sync_connect_folder,
            sync::sync_connect_gdrive,
            sync::sync_disconnect,
            sync::sync_set_books,
            sync::sync_now,
            updates::update_check,
            updates::update_install,
        ])
        .run(tauri::generate_context!())
        .expect("error while running the application");
}
