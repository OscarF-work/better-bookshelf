//! Tauri shell: exposes the library core to the web UI as commands.

#[cfg(target_os = "linux")]
mod audio_server;
mod sync;
mod updates;

use std::path::PathBuf;
use std::sync::Mutex;

use library_core::db::{BookQuery, MetadataPatch, MAX_CUSTOM_COVER_BYTES};
use library_core::formats::audio::AUDIO_EXTENSIONS;
use library_core::import::{ImportOutcome, ImportProgress, Origin};
use library_core::sources::{Feed, SourceInfo, SourceRegistry};
use library_core::staging::Staging;
use library_core::{
    Annotation, AnnotationInput, AudioInfo, Book, Library, ReadingProgress, SeriesAssign, Shelf,
};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State};

struct AppState {
    library: Mutex<Library>,
    /// Book opened from the command line / a file association, waiting for
    /// the UI to pick it up with `take_pending_open`.
    pending_open: Mutex<Option<i64>>,
    sources: SourceRegistry,
    /// Streams audiobook tracks to the webview. Started when first needed.
    #[cfg(target_os = "linux")]
    audio_server: std::sync::OnceLock<Option<audio_server::AudioServer>>,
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

#[derive(Serialize)]
struct LibraryInfo {
    root: String,
    /// Everything the import dialog accepts, audio included.
    extensions: Vec<&'static str>,
    audio_extensions: Vec<&'static str>,
}

#[tauri::command]
fn library_info(state: State<AppState>) -> CmdResult<LibraryInfo> {
    let lib = lock(&state)?;
    Ok(LibraryInfo {
        root: lib.root().to_string_lossy().into_owned(),
        extensions: library_core::Format::import_extensions(),
        audio_extensions: AUDIO_EXTENSIONS.to_vec(),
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

/// Tracks and chapters of an audiobook, for the player.
#[tauri::command]
fn audio_info(app: AppHandle, id: i64) -> CmdResult<AudioInfo> {
    let state = app.state::<AppState>();
    #[allow(unused_mut)]
    let mut info = lock(&state)?.audio_info(id).map_err(err)?;
    // WebKitGTK plays media through GStreamer, which can't read Tauri's
    // asset:// URLs, so on Linux tracks come over HTTP from this process.
    #[cfg(target_os = "linux")]
    if let Some(server) = audio_server(&app) {
        for t in &mut info.tracks {
            t.url = Some(server.url(id, t.index));
        }
    }
    Ok(info)
}

#[cfg(target_os = "linux")]
fn audio_server(app: &AppHandle) -> Option<&audio_server::AudioServer> {
    app.state::<AppState>()
        .inner()
        .audio_server
        .get_or_init(|| {
            let app = app.clone();
            audio_server::AudioServer::start(move |book, index| {
                let state = app.state::<AppState>();
                let lib = state.library.lock().ok()?;
                lib.audio_track_path(book, index).ok()?
            })
            .map_err(|e| tracing::warn!("could not start the audio server: {e}"))
            .ok()
        })
        .as_ref()
}

#[tauri::command]
fn update_metadata(state: State<AppState>, id: i64, patch: MetadataPatch) -> CmdResult<Book> {
    lock(&state)?.update_metadata(id, &patch).map_err(err)
}

/// Use a picked PNG or JPEG as a book's cover. `path` is a content:// URI on
/// Android.
#[tauri::command]
async fn set_custom_cover(app: AppHandle, id: i64, path: String) -> CmdResult<Book> {
    use std::io::Read;
    tauri::async_runtime::spawn_blocking(move || {
        let file = if path.starts_with("content://") {
            open_uri(&app, &path)
        } else {
            std::fs::File::open(&path)
        };
        let mut image = Vec::new();
        // One byte over the limit is enough for the library to refuse it.
        file.map_err(err)?
            .take(MAX_CUSTOM_COVER_BYTES + 1)
            .read_to_end(&mut image)
            .map_err(err)?;
        lock(&app.state::<AppState>())?
            .set_custom_cover(id, &image)
            .map_err(err)
    })
    .await
    .map_err(err)?
}

#[tauri::command]
fn clear_custom_cover(state: State<AppState>, id: i64) -> CmdResult<Book> {
    lock(&state)?.clear_custom_cover(id).map_err(err)
}

#[tauri::command]
fn delete_book(state: State<AppState>, id: i64) -> CmdResult<()> {
    lock(&state)?.delete_book(id).map_err(err)
}

/// Save the place in a book. With `at` (ms since 1970) it is recorded as
/// reached at that time, and only if the book has no newer place; `finished`
/// then also marks the book finished. Returns whether it was saved.
#[tauri::command]
fn set_progress(
    state: State<AppState>,
    id: i64,
    progress: ReadingProgress,
    at: Option<i64>,
    finished: Option<bool>,
) -> CmdResult<bool> {
    let mut lib = lock(&state)?;
    let finished = finished.unwrap_or(false);
    if let Some(at) = at {
        return lib
            .set_progress_at(id, &progress, at, finished)
            .map_err(err);
    }
    lib.set_progress(id, &progress).map_err(err)?;
    if finished {
        lib.set_finished(&[id], true).map_err(err)?;
    }
    Ok(true)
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
        let outcomes = match run_import(&app, &files, Origin::User) {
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

/// Import files and/or folders given as filesystem paths (desktop). Audio
/// files are grouped into audiobooks.
#[tauri::command]
async fn import_paths(app: AppHandle, paths: Vec<String>) -> CmdResult<Vec<ImportOutcome>> {
    tauri::async_runtime::spawn_blocking(move || {
        let paths: Vec<PathBuf> = paths.into_iter().map(PathBuf::from).collect();
        run_import(&app, &paths, Origin::User)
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
    tauri::async_runtime::spawn_blocking(move || {
        let outcomes = import_uris(&app, &[UriItem { uri, name }])?;
        first_outcome(outcomes)
    })
    .await
    .map_err(err)?
}

/// A file picked on Android: its content:// URI and display name.
#[derive(Deserialize)]
struct UriItem {
    uri: String,
    name: String,
}

/// Import several picked files at once, so the tracks of an audiobook end up
/// in one book.
#[tauri::command]
async fn import_audio_uris(app: AppHandle, items: Vec<UriItem>) -> CmdResult<Vec<ImportOutcome>> {
    tauri::async_runtime::spawn_blocking(move || import_uris(&app, &items))
        .await
        .map_err(err)?
}

/// A zip can hold several books where the caller expects one: prefer one that
/// was added.
fn first_outcome(mut v: Vec<ImportOutcome>) -> CmdResult<ImportOutcome> {
    if v.is_empty() {
        return Err("nothing imported".to_string());
    }
    let i = v
        .iter()
        .position(|o| matches!(o, ImportOutcome::Added { .. }))
        .unwrap_or(0);
    Ok(v.swap_remove(i))
}

fn import_uris(app: &AppHandle, items: &[UriItem]) -> CmdResult<Vec<ImportOutcome>> {
    // Inside the library folder: audiobooks are big, and from here the copies
    // can be moved into place instead of being copied again.
    let staging = scratch(app)?;
    let (files, failed) = copy_picks(items, staging.path(), |i, item, dest| {
        if items.len() > 1 {
            let _ = app.emit(
                "import-progress",
                ImportProgress {
                    done: i,
                    total: items.len(),
                    title: Some(item.name.clone()),
                    fraction: None,
                },
            );
        }
        copy_uri(app, &item.uri, dest)
    });
    let mut out = run_import(app, &files, Origin::Temporary)?;
    out.extend(failed);
    Ok(out)
}

/// Copy picked files into `dir`. One that can't be read doesn't hold up the
/// rest; it comes back as a failed import.
fn copy_picks(
    items: &[UriItem],
    dir: &std::path::Path,
    mut copy: impl FnMut(usize, &UriItem, &std::path::Path) -> std::io::Result<()>,
) -> (Vec<PathBuf>, Vec<ImportOutcome>) {
    let (mut files, mut failed) = (Vec::new(), Vec::new());
    for (i, item) in items.iter().enumerate() {
        let tmp = unused_name(dir, &temp_file_name(&item.name));
        match copy(i, item, &tmp) {
            Ok(()) => files.push(tmp),
            Err(e) => {
                // Perhaps half of it was written.
                let _ = std::fs::remove_file(&tmp);
                failed.push(ImportOutcome::Failed {
                    path: item.name.clone(),
                    error: e.to_string(),
                });
            }
        }
    }
    (files, failed)
}

fn scratch(app: &AppHandle) -> CmdResult<Staging> {
    let root = lock(&app.state::<AppState>())?.root().to_path_buf();
    Staging::new(&root).map_err(err)
}

/// `name` in `dir`, or "name (2)" and so on if it's taken.
fn unused_name(dir: &std::path::Path, name: &str) -> PathBuf {
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) => (s, format!(".{e}")),
        None => (name, String::new()),
    };
    let mut path = dir.join(name);
    let mut n = 2;
    while path.exists() {
        path = dir.join(format!("{stem} ({n}){ext}"));
        n += 1;
    }
    path
}

/// Open a file the platform only exposes as a content:// URI.
fn open_uri(app: &AppHandle, uri: &str) -> std::io::Result<std::fs::File> {
    use std::io::Error;
    use tauri_plugin_fs::{FilePath, FsExt, OpenOptions};
    if !uri.starts_with("content://") {
        return Err(Error::other(format!("not a content URI: {uri}")));
    }
    let path: FilePath = uri.parse().map_err(Error::other)?;
    let mut opts = OpenOptions::new();
    opts.read(true);
    app.fs().open(path, opts)
}

fn copy_uri(app: &AppHandle, uri: &str, dest: &std::path::Path) -> std::io::Result<()> {
    use std::io::{Error, Read};
    let mut src = open_uri(app, uri)?;
    let mut dst = std::fs::File::create(dest)?;
    let mut head = Vec::new();
    (&mut src).take(12).read_to_end(&mut head)?;
    let max = library_core::import::max_incoming_size(&head);
    let mut body = head.as_slice().chain(src);
    let n = std::io::copy(&mut (&mut body).take(max + 1), &mut dst)?;
    if n > max {
        return Err(Error::other(format!(
            "the file is larger than {} GB",
            max >> 30
        )));
    }
    Ok(())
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

/// Import without blocking the rest of the app: the library is only locked
/// for moments. Synchronous commands run on the main thread, and would freeze
/// the window while waiting for it.
fn run_import(app: &AppHandle, paths: &[PathBuf], origin: Origin) -> CmdResult<Vec<ImportOutcome>> {
    let state = app.state::<AppState>();
    Ok(library_core::import::import_paths(
        &state.library,
        paths,
        origin,
        |p| {
            let _ = app.emit("import-progress", p);
        },
    ))
}

// ---------- Book sources ----------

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
        let dir = scratch(&app)?;
        let path = app
            .state::<AppState>()
            .sources
            .download(&id, &url, &title, &mime, dir.path())
            .map_err(err)?;
        first_outcome(run_import(&app, &[path], Origin::Temporary)?)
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
        .plugin(tauri_plugin_audiobook::init())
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
                #[cfg(target_os = "linux")]
                audio_server: Default::default(),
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
            audio_info,
            update_metadata,
            set_custom_cover,
            clear_custom_cover,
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
            import_audio_uris,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_unreadable_pick_does_not_stop_the_others() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("picks");
        std::fs::create_dir(&dir).unwrap();
        let items: Vec<UriItem> = ["Notes.txt", "lost", "Notes.txt", "More.txt"]
            .into_iter()
            .enumerate()
            .map(|(i, name)| UriItem {
                uri: format!("content://x/{i}"),
                name: name.into(),
            })
            .collect();
        let (files, failed) = copy_picks(&items, &dir, |i, item, dest| {
            std::fs::write(dest, format!("text {i}"))?;
            match item.name.as_str() {
                "lost" => Err(std::io::Error::other("the cloud is away")),
                _ => Ok(()),
            }
        });
        assert_eq!(files.len(), 3);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 3);
        match &failed[..] {
            [ImportOutcome::Failed { path, error }] => {
                assert_eq!(
                    (path.as_str(), error.as_str()),
                    ("lost", "the cloud is away")
                )
            }
            o => panic!("unexpected {o:?}"),
        }
        let lib = Mutex::new(Library::open(tmp.path().join("lib")).unwrap());
        let out = library_core::import::import_paths(&lib, &files, Origin::Temporary, |_| {});
        assert!(out.iter().all(|o| matches!(o, ImportOutcome::Added { .. })));
        assert_eq!(out.len(), 3);
    }
}
