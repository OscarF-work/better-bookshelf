//! Importing audiobooks, on tiny files made with ffmpeg (plain tones).

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use library_core::db::BookQuery;
use library_core::formats::audio;
use library_core::import::{
    import_file, import_paths, scan_folder, ImportOutcome, ImportProgress, Origin,
};
use library_core::{Book, Format, Library};
use lofty::config::WriteOptions;
use lofty::tag::{Accessor, ItemKey, Tag, TagExt, TagType};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/audio")
        .join(name)
}

struct Env {
    _tmp: tempfile::TempDir,
    src: PathBuf,
    root: PathBuf,
    lib: Mutex<Library>,
}

fn env() -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let (src, root) = (tmp.path().join("src"), tmp.path().join("lib"));
    std::fs::create_dir_all(&src).unwrap();
    Env {
        lib: Mutex::new(Library::open(&root).unwrap()),
        _tmp: tmp,
        src,
        root,
    }
}

impl Env {
    fn put(&self, from: &str, to: &str) -> PathBuf {
        let p = self.src.join(to);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::copy(fixture(from), &p).unwrap();
        p
    }

    fn import(&self, paths: &[PathBuf]) -> Vec<ImportOutcome> {
        import_paths(&self.lib, paths, Origin::User, |_| {})
    }

    fn import_books(&self, paths: &[PathBuf]) -> Vec<Book> {
        self.import(paths).into_iter().map(added).collect()
    }

    fn tracks(&self, b: &Book) -> Vec<String> {
        let info = self.lib.lock().unwrap().audio_info(b.id).unwrap();
        info.tracks.into_iter().map(|t| t.title).collect()
    }

    /// Nothing was added, and nothing is left on disk.
    fn assert_empty(&self) {
        let lib = self.lib.lock().unwrap();
        assert!(lib.list_books(&BookQuery::default()).unwrap().is_empty());
        for dir in ["books", "covers", "incoming"] {
            assert_eq!(files_in(&self.root.join(dir)), Vec::<PathBuf>::new());
        }
    }
}

fn files_in(dir: &Path) -> Vec<PathBuf> {
    let Ok(d) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    d.map(|e| e.unwrap().path()).collect()
}

fn added(o: ImportOutcome) -> Book {
    match o {
        ImportOutcome::Added { book } => *book,
        o => panic!("unexpected {o:?}"),
    }
}

fn error(o: &ImportOutcome) -> &str {
    match o {
        ImportOutcome::Failed { error, .. } => error,
        o => panic!("unexpected {o:?}"),
    }
}

fn tag(p: &Path, title: &str, album: &str, disc: u32, track: u32) {
    let mut t = Tag::new(TagType::Id3v2);
    if !title.is_empty() {
        t.set_title(title.into());
    }
    if !album.is_empty() {
        t.set_album(album.into());
    }
    if disc > 0 {
        t.set_disk(disc);
    }
    if track > 0 {
        t.set_track(track);
    }
    t.insert_text(ItemKey::AlbumArtist, "Mara Quill".into());
    t.save_to_path(p, WriteOptions::default()).unwrap();
}

fn zip_of(dest: &Path, entries: &[(&str, Vec<u8>)]) {
    let mut z = zip::ZipWriter::new(std::fs::File::create(dest).unwrap());
    let opts = zip::write::SimpleFileOptions::default();
    for (name, bytes) in entries {
        z.start_file(*name, opts).unwrap();
        z.write_all(bytes).unwrap();
    }
    z.finish().unwrap();
}

fn bytes(name: &str) -> Vec<u8> {
    std::fs::read(fixture(name)).unwrap()
}

#[test]
fn m4b_with_chapters_and_cover() {
    let e = env();
    let src = e.put("book.m4b", "whatever.m4b");
    let b = e.import_books(std::slice::from_ref(&src)).remove(0);
    assert_eq!(b.format, Format::Audio);
    assert_eq!(b.title, "The Paper Lantern");
    assert_eq!(b.authors, ["Mara Quill"]);
    assert_eq!(b.narrator.as_deref(), Some("Jonas Reed"));
    assert_eq!(
        b.description.as_deref(),
        Some("A short tone made for testing.")
    );
    assert_eq!(b.track_count, Some(1));
    let ms = b.duration_ms.unwrap();
    assert!((2900..3300).contains(&ms), "{ms}");
    assert!(b.path.ends_with("The Paper Lantern.m4b"));
    assert_eq!(
        std::fs::read(&b.path).unwrap(),
        std::fs::read(&src).unwrap()
    );
    assert_eq!(
        std::fs::read(b.cover_path.as_ref().unwrap()).unwrap(),
        bytes("cover.jpg")
    );
    let lib = e.lib.lock().unwrap();
    let info = lib.audio_info(b.id).unwrap();
    assert_eq!((info.id, info.duration_ms), (b.id, ms));
    assert_eq!(info.tracks[0].path, b.path);
    assert_eq!(info.tracks[0].url, None);
    let chapters: Vec<_> = info
        .chapters
        .iter()
        .map(|c| (c.index, c.title.as_str(), c.start_ms, c.end_ms))
        .collect();
    assert_eq!(
        chapters,
        [
            (0, "Opening", 0, 1000),
            (1, "The Lantern é", 1000, 2200),
            (2, "Closing", 2200, ms)
        ]
    );
    assert_eq!(
        library_core::import::hash_file(&src).unwrap().0,
        b.file_hash
    );
    // Search finds the narrator; the JSON has the fields the UI reads.
    let q = BookQuery {
        search: Some("jonas".into()),
        ..Default::default()
    };
    assert_eq!(lib.list_books(&q).unwrap().len(), 1);
    let json = serde_json::to_value(&b).unwrap();
    assert_eq!(json["format"], "audio");
    assert_eq!(json["duration_ms"], ms);
    assert_eq!(json["track_count"], 1);
}

#[test]
fn mp3_chapters() {
    let p = audio::probe(&fixture("chapters.mp3")).unwrap();
    let c: Vec<_> = p.chapters.iter().map(|(t, s)| (t.as_str(), *s)).collect();
    assert_eq!(
        c,
        [("Opening", 0), ("The Lantern é", 1000), ("Closing", 2200)]
    );
    assert_eq!(p.year, Some(2021));
    assert_eq!(p.narrator.as_deref(), Some("Jonas Reed"));
}

#[test]
fn every_audio_format_imports() {
    let e = env();
    for ext in ["aac", "flac", "ogg", "opus", "wav"] {
        let f = e.put(&format!("tone.{ext}"), &format!("{ext}/Tone {ext}.{ext}"));
        let b = e.import_books(&[f]).remove(0);
        assert!(b.path.ends_with(ext), "{}", b.path);
        assert!(b.duration_ms.unwrap() > 200, "{ext}");
        assert_eq!(b.narrator, None);
    }
    // Android's picker can hide the extension.
    let f = e.put("plain1.mp3", "audio:1234");
    assert!(e.import_books(&[f])[0].path.ends_with(".mp3"));
}

#[test]
fn folder_of_tracks_sorts_by_name_without_numbers() {
    let e = env();
    // Names only, so 2 must come before 10.
    e.put("plain1.mp3", "Harbor Lights/Part 1.mp3");
    e.put("plain2.mp3", "Harbor Lights/Part 2.mp3");
    e.put("plain3.mp3", "Harbor Lights/Part 10.mp3");
    e.put("cover.jpg", "Harbor Lights/Folder.JPG");
    e.put("plain1.mp3", "Harbor Lights/._Part 1.mp3");
    let b = e.import_books(std::slice::from_ref(&e.src)).remove(0);
    assert_eq!(b.title, "Harbor Lights");
    assert_eq!(e.tracks(&b), ["Part 1", "Part 2", "Part 10"]);
    assert_eq!(b.track_count, Some(3));
    assert!(b.cover_path.is_some());
    assert_eq!(
        Path::new(&b.path),
        e.root.join("books").join(b.id.to_string())
    );

    let info = e.lib.lock().unwrap().audio_info(b.id).unwrap();
    // One chapter per track, end to end.
    assert_eq!(info.chapters.len(), 3);
    for (t, c) in info.tracks.iter().zip(&info.chapters) {
        assert_eq!((t.start_ms, &t.title), (c.start_ms, &c.title));
        assert_eq!(c.end_ms, t.start_ms + t.duration_ms);
        assert!(Path::new(&t.path).is_file());
    }
    assert_eq!(info.chapters[2].end_ms, b.duration_ms.unwrap());
    assert_eq!(info.tracks[1].start_ms, info.tracks[0].duration_ms);
}

#[test]
fn discs_merge_and_albums_split() {
    let e = env();
    let t = |from: &str, to: &str, album: &str, disc, n| {
        let p = e.put(from, to);
        let name = Path::new(to)
            .file_stem()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        tag(&p, &name, album, disc, n);
    };
    // Track numbers restart on every disc.
    t("plain1.mp3", "Saltmarsh/CD1/a.mp3", "Saltmarsh CD1", 0, 1);
    t("plain2.mp3", "Saltmarsh/CD2/b.mp3", "Saltmarsh CD2", 0, 2);
    t("plain3.mp3", "Saltmarsh/CD2/c.mp3", "Saltmarsh CD2", 0, 1);
    // Two books in one folder.
    t("plain1.mp3", "mixed/x2.mp3", "First Tide", 0, 2);
    t("plain2.mp3", "mixed/x1.mp3", "First Tide", 0, 1);
    t("plain3.mp3", "mixed/y.mp3", "Second Tide", 0, 1);
    // Whole books side by side.
    e.put("book.m4b", "mixed/one.m4b");

    let mut books = e.import_books(std::slice::from_ref(&e.src));
    books.sort_by(|a, b| a.title.cmp(&b.title));
    let got: Vec<_> = books
        .iter()
        .map(|b| (b.title.as_str(), e.tracks(b).join(" ")))
        .collect();
    let want = [
        ("First Tide", "x1 x2"),
        ("Saltmarsh", "a c b"),
        ("Second Tide", "y"),
        ("The Paper Lantern", "The Paper Lantern"),
    ];
    assert_eq!(got, want.map(|(a, b)| (a, b.to_string())));
    assert_eq!(books[1].authors, ["Mara Quill"]);
}

#[test]
fn loose_files_make_one_book() {
    let e = env();
    let files = [
        e.put("plain1.mp3", "Low Tide - 1.mp3"),
        e.put("plain2.mp3", "Low Tide - 2.mp3"),
    ];
    let b = e.import_books(&files).remove(0);
    assert_eq!((b.title.as_str(), b.track_count), ("Low Tide", Some(2)));
}

#[test]
fn zip_and_folder_are_the_same_book() {
    let e = env();
    e.put("plain1.mp3", "Harbor/1.mp3");
    e.put("plain2.mp3", "Harbor/2.mp3");
    let zip = e.src.join("Harbor.zip");
    zip_of(
        &zip,
        &[
            // Other names and another order: the tracks decide.
            ("Harbor/b.mp3", bytes("plain1.mp3")),
            ("Harbor/a.mp3", bytes("plain2.mp3")),
            ("Harbor/cover.jpg", bytes("cover.jpg")),
            ("__MACOSX/Harbor/._a.mp3", b"junk".to_vec()),
            ("Harbor/readme.txt", b"hello".to_vec()),
        ],
    );
    let b = e.import_books(std::slice::from_ref(&zip)).remove(0);
    assert_eq!(b.title, "Harbor");
    assert_eq!(e.tracks(&b), ["a", "b"]);
    assert!(b.cover_path.is_some());
    assert_eq!(files_in(&e.root.join("incoming")).len(), 0);
    match &e.import(&[e.src.join("Harbor")])[..] {
        [ImportOutcome::Duplicate { existing_id, .. }] => assert_eq!(*existing_id, b.id),
        o => panic!("unexpected {o:?}"),
    }
    assert_eq!(files_in(&e.root.join("books")).len(), 1);
    assert_eq!(files_in(&e.root.join("incoming")).len(), 0);
}

#[test]
fn zip_with_several_books() {
    let e = env();
    let zip = e.src.join("pack.zip");
    zip_of(
        &zip,
        &[
            ("One/1.mp3", bytes("plain1.mp3")),
            ("One/2.mp3", bytes("plain2.mp3")),
            ("Two.m4b", bytes("book.m4b")),
        ],
    );
    let mut titles: Vec<_> = e
        .import_books(std::slice::from_ref(&zip))
        .into_iter()
        .map(|b| b.title)
        .collect();
    titles.sort();
    assert_eq!(titles, ["One", "The Paper Lantern"]);
    // The reader's own zip is untouched.
    assert!(zip.exists());
}

#[test]
fn zip_entries_cannot_escape() {
    let e = env();
    let zip = e.src.join("slip.zip");
    zip_of(
        &zip,
        &[
            ("../../../evil.mp3", bytes("plain1.mp3")),
            ("..\\..\\evil2.mp3", bytes("plain2.mp3")),
            ("/abs/evil3.mp3", bytes("plain3.mp3")),
        ],
    );
    let before: Vec<_> = files_in(e.root.parent().unwrap());
    for b in e.import_books(&[zip]) {
        let info = e.lib.lock().unwrap().audio_info(b.id).unwrap();
        for t in info.tracks {
            let real = std::fs::canonicalize(&t.path).unwrap();
            let books = std::fs::canonicalize(e.root.join("books")).unwrap();
            assert!(real.starts_with(books), "{}", t.path);
        }
    }
    assert_eq!(files_in(e.root.parent().unwrap()), before);
    assert_eq!(files_in(&e.src).len(), 1);
    assert!(!Path::new("/abs/evil3.mp3").exists());
}

#[test]
fn zip_bombs_are_refused() {
    let e = env();
    let zip = e.src.join("bomb.zip");
    let mut z = zip::ZipWriter::new(std::fs::File::create(&zip).unwrap());
    let opts = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    z.start_file("big.wav", opts).unwrap();
    let block = vec![0u8; 1 << 20];
    for _ in 0..80 {
        z.write_all(&block).unwrap();
    }
    z.finish().unwrap();
    assert!(error(&e.import(&[zip])[0]).contains("too large"));
    e.assert_empty();
}

#[test]
fn comic_zips_stay_comics() {
    let e = env();
    let zip = e.src.join("Comic.zip");
    zip_of(
        &zip,
        &[("1.jpg", bytes("cover.jpg")), ("2.jpg", bytes("cover.jpg"))],
    );
    let b = e.import_books(std::slice::from_ref(&zip)).remove(0);
    assert_eq!(b.format, Format::Cbz);
    assert_eq!((b.duration_ms, b.track_count), (None, None));
    // A folder import doesn't pick up zips that aren't audiobooks.
    assert!(scan_folder(&e.src).is_empty());
}

#[test]
fn protected_files_are_refused() {
    let e = env();
    let aax = e.src.join("book.aax");
    std::fs::write(&aax, b"\0\0\0\x20ftypaax \0\0\0\0").unwrap();
    // Renamed, so only the content gives it away.
    let renamed = e.src.join("book.m4b");
    std::fs::copy(&aax, &renamed).unwrap();
    let zip = e.src.join("book.zip");
    zip_of(&zip, &[("book.aax", b"x".to_vec())]);
    for f in [&aax, &renamed, &zip] {
        let o = e.import(std::slice::from_ref(f));
        assert_eq!(o.len(), 1);
        assert!(error(&o[0]).contains("copy protected"), "{o:?}");
    }
    assert_eq!(e.import(std::slice::from_ref(&e.src)).len(), 3);
    e.assert_empty();
}

#[test]
fn damaged_audio_leaves_nothing_behind() {
    let e = env();
    let junk = e.src.join("junk.mp3");
    std::fs::write(&junk, "not audio at all ".repeat(50)).unwrap();
    let empty = e.src.join("empty.m4b");
    std::fs::write(&empty, "").unwrap();
    assert!(error(&e.import(&[junk])[0]).contains("junk.mp3"));
    error(&e.import(&[empty])[0]);

    // One bad track fails its book.
    e.put("plain1.mp3", "Book/1.mp3");
    std::fs::write(e.src.join("Book/2.mp3"), "nope").unwrap();
    let o = e.import(&[e.src.join("Book")]);
    assert_eq!(o.len(), 1);
    assert!(error(&o[0]).contains("2.mp3"));

    // Cut and scrambled files must not panic or hang, whatever comes out.
    for name in ["book.m4b", "chapters.mp3", "tone.ogg", "tone.flac"] {
        let good = bytes(name);
        for i in 0..60usize {
            let mut b = good.clone();
            if i % 2 == 0 {
                b.truncate(good.len() * i / 60);
            } else {
                for k in 0..20 {
                    let at = (i * 7919 + k * 104_729) % b.len();
                    b[at] = b[at].wrapping_add((i + k) as u8 | 1);
                }
            }
            let f = e.src.join(format!("x-{name}"));
            std::fs::write(&f, b).unwrap();
            let _ = audio::probe(&f);
            let _ = audio::embedded_cover(&f);
        }
    }
    e.assert_empty();
}

#[test]
fn delete_removes_every_track_and_nothing_else() {
    let e = env();
    e.put("plain1.mp3", "A/1.mp3");
    e.put("plain2.mp3", "A/2.mp3");
    e.put("plain1.mp3", "B/1.mp3");
    e.put("plain3.mp3", "B/2.mp3");
    let books = e.import_books(std::slice::from_ref(&e.src));
    assert_eq!(books.len(), 2);
    let keep = e.lib.lock().unwrap().audio_info(books[1].id).unwrap();
    let lib = e.lib.lock().unwrap();
    assert!(lib.delete_books(&[books[0].id]).is_empty());
    assert!(!Path::new(&books[0].path).exists());
    assert!(lib.audio_track_path(books[0].id, 0).unwrap().is_none());
    assert!(keep.tracks.iter().all(|t| Path::new(&t.path).exists()));

    // A track path pointing outside the library is never deleted or served.
    let outside = e.src.join("A/1.mp3");
    let db = rusqlite::Connection::open(e.root.join("library.db")).unwrap();
    let climb = format!("{}/books/../../src/A/2.mp3", e.root.display());
    for (idx, p) in [(0, outside.to_str().unwrap()), (1, climb.as_str())] {
        db.execute(
            "UPDATE audio_tracks SET path = ?1 WHERE book_id = ?2 AND idx = ?3",
            rusqlite::params![p, books[1].id, idx],
        )
        .unwrap();
        assert!(lib.audio_track_path(books[1].id, idx).unwrap().is_none());
    }
    lib.delete_book(books[1].id).unwrap();
    assert!(outside.exists());
    assert!(e.src.join("A/2.mp3").exists());
}

#[test]
fn temporary_files_are_moved_and_progress_is_reported() {
    let e = env();
    let files = [
        e.put("plain1.mp3", "tmp1/1.mp3"),
        e.put("plain2.mp3", "tmp1/2.mp3"),
        e.put("book.m4b", "tmp1/x.m4b"),
    ];
    let mut seen: Vec<ImportProgress> = Vec::new();
    let o = import_paths(&e.lib, &files, Origin::Temporary, |p| {
        // The library is free while files are being read and copied.
        assert!(e.lib.try_lock().is_ok());
        seen.push(p.clone());
    });
    assert_eq!(o.len(), 2);
    assert!(files.iter().all(|f| !f.exists()));
    assert!(seen.iter().all(|p| p.total == 2 && p.done <= 2));
    assert!(seen.windows(2).all(|w| w[0].done <= w[1].done));
    assert!(seen
        .iter()
        .any(|p| p.done == 0 && p.fraction.is_some_and(|f| f > 0.4)));
    assert_eq!(seen.last().unwrap().done, 2);
}

#[test]
fn import_file_takes_audio_too() {
    let e = env();
    let f = e.put("plain1.mp3", "Solo.mp3");
    let b = added(import_file(&mut e.lib.lock().unwrap(), &f));
    assert_eq!((b.format, b.title.as_str()), (Format::Audio, "Solo"));
    assert!(matches!(
        import_file(&mut e.lib.lock().unwrap(), &f),
        ImportOutcome::Duplicate { .. }
    ));
}

/// What Android's picker gives: files without an extension, in a scratch
/// folder they are moved out of.
#[test]
fn temporary_files_without_an_extension() {
    let e = env();
    let files = [
        e.put("plain1.mp3", "tmp/1000"),
        e.put("plain2.mp3", "tmp/1001"),
        e.put("book.m4b", "tmp/1002"),
        e.put("tone.flac", "tmp/other/1003"),
    ];
    let books: Vec<Book> = import_paths(&e.lib, &files, Origin::Temporary, |_| {})
        .into_iter()
        .map(added)
        .collect();
    let mut got: Vec<_> = books
        .iter()
        .map(|b| (b.track_count.unwrap(), b.path.rsplit('.').next().unwrap()))
        .collect();
    got.sort();
    assert_eq!(got.len(), 3);
    assert_eq!(got[0], (1, "flac"));
    assert_eq!(got[1], (1, "m4b"));
    let two = books.iter().find(|b| b.track_count == Some(2)).unwrap();
    for t in e.lib.lock().unwrap().audio_info(two.id).unwrap().tracks {
        assert!(t.path.ends_with(".mp3") && Path::new(&t.path).is_file());
    }
    assert!(files.iter().all(|f| !f.exists()));
}

/// Each m4b is a book, also when only its content says it's an m4b.
#[test]
fn m4bs_without_an_extension_stay_apart() {
    let e = env();
    let a = e.put("book.m4b", "tmp/1000");
    let b = e.src.join("tmp/1001");
    // Another file with the same tags: a free atom at the end.
    let mut other = bytes("book.m4b");
    other.extend(b"\0\0\0\x0cfreeabcd");
    std::fs::write(&b, other).unwrap();
    let o = import_paths(&e.lib, &[a, b], Origin::Temporary, |_| {});
    let books: Vec<Book> = o.into_iter().map(added).collect();
    assert_eq!(books.len(), 2);
    assert!(books.iter().all(|b| b.track_count == Some(1)));
}

/// `books/` as a link to another disk: a rename into it fails there.
#[cfg(target_os = "linux")]
#[test]
fn books_folder_on_another_disk() {
    use std::os::unix::fs::MetadataExt;
    let tmp = tempfile::tempdir().unwrap();
    let Ok(other) = tempfile::tempdir_in("/dev/shm") else {
        return;
    };
    let dev = |p: &Path| std::fs::metadata(p).unwrap().dev();
    if dev(tmp.path()) == dev(other.path()) {
        eprintln!("skipped: no second file system here");
        return;
    }
    let root = tmp.path().join("lib");
    std::fs::create_dir_all(&root).unwrap();
    std::os::unix::fs::symlink(other.path(), root.join("books")).unwrap();
    // Left by a crash.
    std::fs::create_dir_all(other.path().join(".incoming/dead")).unwrap();
    let lib = Mutex::new(Library::open(&root).unwrap());
    assert!(!other.path().join(".incoming/dead").exists());

    let text = tmp.path().join("Notes.txt");
    std::fs::write(&text, "hello").unwrap();
    for origin in [Origin::User, Origin::Temporary] {
        let track = tmp.path().join("1.mp3");
        let from = if origin == Origin::User { 1 } else { 2 };
        std::fs::copy(fixture(&format!("plain{from}.mp3")), &track).unwrap();
        let o = import_paths(&lib, &[track], origin, |_| {
            assert!(lib.try_lock().is_ok());
        });
        for o in o {
            assert!(Path::new(&added(o).path).is_file());
        }
    }
    let b = added(import_paths(&lib, &[text], Origin::User, |_| {}).remove(0));
    assert_eq!(std::fs::read(&b.path).unwrap(), b"hello");
    let junk = tmp.path().join("junk.mp3");
    std::fs::write(&junk, "no audio").unwrap();
    error(&import_paths(&lib, &[junk], Origin::User, |_| {})[0]);

    // Three books, and nothing else on either disk.
    let mut left = files_in(other.path());
    left.retain(|p| !p.ends_with(".incoming"));
    assert_eq!(left.len(), 3, "{left:?}");
    assert!(files_in(&other.path().join(".incoming")).is_empty());
    assert!(files_in(&root.join("incoming")).is_empty());
}

/// A variable bitrate and no header that gives the length.
#[test]
fn mp3_without_a_length_header_is_counted() {
    let e = env();
    let frame = |index: u8, len: usize| {
        let mut f = vec![0xFF, 0xFB, index << 4, 0];
        f.resize(len, 0);
        f
    };
    // 10 s at 128 kbit/s, then 30 s at 32.
    let mut b = frame(9, 417).repeat(383);
    b.extend(frame(1, 104).repeat(1149));
    let p = e.src.join("long.mp3");
    std::fs::write(&p, b).unwrap();
    let ms = audio::probe(&p).unwrap().duration_ms;
    assert!((40_000..40_050).contains(&ms), "{ms}");
}
