use std::path::Path;
use std::sync::Mutex;

use super::*;
use crate::db::BookQuery;
use crate::{AnnotationInput, BookMetadata, Format, ReadingProgress};

struct Dev {
    _dir: tempfile::TempDir,
    lib: Mutex<Library>,
}

fn device(name: &str) -> Dev {
    let dir = tempfile::tempdir().unwrap();
    let lib = Library::open(dir.path()).unwrap();
    lib.set_sync_device_name(name).unwrap();
    Dev {
        _dir: dir,
        lib: Mutex::new(lib),
    }
}

impl Dev {
    fn add_book(&self, hash: &str, title: &str) -> i64 {
        let meta = BookMetadata {
            title: Some(title.into()),
            authors: vec!["Ann Author".into()],
            ..Default::default()
        };
        self.lib
            .lock()
            .unwrap()
            .insert_book(
                &meta,
                Format::Epub,
                Path::new(&format!("/x/{hash}.epub")),
                hash,
                1,
            )
            .unwrap()
            .id
    }

    fn id(&self, hash: &str) -> i64 {
        self.lib
            .lock()
            .unwrap()
            .find_by_hash(hash)
            .unwrap()
            .unwrap()
    }

    fn sync(&self, t: &FolderTransport) -> SyncReport {
        sync(&self.lib, t).unwrap()
    }

    fn shelves(&self) -> Vec<(String, Option<i64>)> {
        let lib = self.lib.lock().unwrap();
        let mut v: Vec<_> = lib
            .shelves()
            .unwrap()
            .into_iter()
            .map(|s| (s.name, s.parent_id))
            .collect();
        v.sort();
        v
    }

    fn notes(&self, hash: &str) -> Vec<String> {
        let id = self.id(hash);
        let mut v: Vec<String> = self
            .lib
            .lock()
            .unwrap()
            .annotations(id)
            .unwrap()
            .into_iter()
            .map(|a| a.note)
            .collect();
        v.sort();
        v
    }
}

fn highlight(note: &str) -> AnnotationInput {
    AnnotationInput {
        id: None,
        kind: "highlight".into(),
        location: format!("epubcfi(/6/4!/4/2/1:{})", note.len()),
        text: "some text".into(),
        note: note.into(),
        ..Default::default()
    }
}

fn pause() {
    // Stamps have millisecond resolution; make "later" unambiguous.
    std::thread::sleep(std::time::Duration::from_millis(5));
}

fn cloud() -> (tempfile::TempDir, FolderTransport) {
    let d = tempfile::tempdir().unwrap();
    let t = FolderTransport::new(d.path());
    (d, t)
}

#[test]
fn reading_position_travels_and_newest_wins() {
    let (_c, t) = cloud();
    let a = device("Desktop");
    let b = device("Phone");
    a.add_book("h1", "Dune");
    b.add_book("h1", "Dune");
    a.sync(&t);
    b.sync(&t);

    let id = a.id("h1");
    a.lib
        .lock()
        .unwrap()
        .set_progress(
            id,
            &ReadingProgress {
                location: "cfi-a".into(),
                fraction: 0.3,
            },
        )
        .unwrap();
    a.sync(&t);
    let r = b.sync(&t);
    let b1 = b.id("h1");
    let bk = b.lib.lock().unwrap().get_book(b1).unwrap();
    assert_eq!(bk.progress.unwrap().location, "cfi-a");
    assert_eq!(r.progress_moves.len(), 1);
    assert_eq!(r.progress_moves[0].device, "Desktop");
    assert_eq!(r.progress_moves[0].to, Some(0.3));

    // The phone reads further, offline; the desktop syncs in between.
    pause();
    let bid = b.id("h1");
    b.lib
        .lock()
        .unwrap()
        .set_progress(
            bid,
            &ReadingProgress {
                location: "cfi-b".into(),
                fraction: 0.5,
            },
        )
        .unwrap();
    a.sync(&t);
    b.sync(&t);
    a.sync(&t);
    let ak = a.lib.lock().unwrap().get_book(id).unwrap();
    assert_eq!(ak.progress.unwrap().location, "cfi-b");
}

#[test]
fn highlights_from_both_devices_are_kept_and_deletes_stick() {
    let (_c, t) = cloud();
    let a = device("A");
    let b = device("B");
    a.add_book("h1", "Dune");
    b.add_book("h1", "Dune");
    let (aid, bid) = (a.id("h1"), b.id("h1"));
    a.lib
        .lock()
        .unwrap()
        .save_annotation(aid, &highlight("from a"))
        .unwrap();
    b.lib
        .lock()
        .unwrap()
        .save_annotation(bid, &highlight("from b"))
        .unwrap();
    a.sync(&t);
    b.sync(&t);
    a.sync(&t);
    assert_eq!(a.notes("h1"), vec!["from a", "from b"]);
    assert_eq!(b.notes("h1"), vec!["from a", "from b"]);

    // B deletes A's highlight and edits its own.
    let anns = b.lib.lock().unwrap().annotations(bid).unwrap();
    let from_a = anns.iter().find(|x| x.note == "from a").unwrap();
    let from_b = anns.iter().find(|x| x.note == "from b").unwrap();
    pause();
    b.lib
        .lock()
        .unwrap()
        .delete_annotation(bid, from_a.id)
        .unwrap();
    let mut edit = highlight("from b, edited");
    edit.id = Some(from_b.id);
    b.lib.lock().unwrap().save_annotation(bid, &edit).unwrap();
    b.sync(&t);
    a.sync(&t);
    assert_eq!(a.notes("h1"), vec!["from b, edited"]);
    // And it stays deleted after more rounds.
    b.sync(&t);
    a.sync(&t);
    assert_eq!(a.notes("h1"), vec!["from b, edited"]);
    assert_eq!(b.notes("h1"), vec!["from b, edited"]);
}

#[test]
fn shelves_sync_rename_nest_and_delete() {
    let (_c, t) = cloud();
    let a = device("A");
    let b = device("B");
    a.add_book("h1", "Dune");
    b.add_book("h1", "Dune");
    a.sync(&t);
    b.sync(&t);

    let a1 = a.id("h1");
    let (fantasy, classics) = {
        let mut l = a.lib.lock().unwrap();
        let f = l.create_shelf("Fantasy", None, None).unwrap();
        let c = l.create_shelf("Classics", None, None).unwrap();
        l.add_to_shelf(f.id, &[a1]).unwrap();
        (f, c)
    };
    a.sync(&t);
    b.sync(&t);
    assert_eq!(
        b.shelves(),
        vec![
            ("Classics".to_string(), None),
            ("Fantasy".to_string(), None)
        ]
    );
    let b1 = b.id("h1");
    let books = b.lib.lock().unwrap().get_book(b1).unwrap().shelves;
    assert_eq!(books.len(), 1);

    // B renames Fantasy; A puts Classics inside Fantasy.
    pause();
    {
        let l = b.lib.lock().unwrap();
        let f = l
            .shelves()
            .unwrap()
            .into_iter()
            .find(|s| s.name == "Fantasy")
            .unwrap();
        l.rename_shelf(f.id, "Fantasy & SF").unwrap();
    }
    a.lib
        .lock()
        .unwrap()
        .place_shelf(classics.id, Some(fantasy.id), None)
        .unwrap();
    b.sync(&t);
    a.sync(&t);
    b.sync(&t);
    let fid_a = fantasy.id;
    assert_eq!(
        a.shelves(),
        vec![
            ("Classics".to_string(), Some(fid_a)),
            ("Fantasy & SF".to_string(), None)
        ]
    );
    assert_eq!(b.shelves().len(), 2);
    assert!(b
        .shelves()
        .iter()
        .any(|(n, p)| n == "Classics" && p.is_some()));

    // A deletes Fantasy & SF: Classics moves up, on both devices.
    pause();
    a.lib.lock().unwrap().delete_shelf(fid_a).unwrap();
    a.sync(&t);
    b.sync(&t);
    assert_eq!(b.shelves(), vec![("Classics".to_string(), None)]);
    assert!(b
        .lib
        .lock()
        .unwrap()
        .get_book(b1)
        .unwrap()
        .shelves
        .is_empty());
}

#[test]
fn shelves_made_on_both_devices_before_sync_become_one() {
    let (_c, t) = cloud();
    let a = device("A");
    let b = device("B");
    a.add_book("h1", "Dune");
    b.add_book("h1", "Dune");
    b.add_book("h2", "Emma");
    let (a1, b2) = (a.id("h1"), b.id("h2"));
    {
        let mut l = a.lib.lock().unwrap();
        let f = l.create_shelf("Favourites", None, None).unwrap();
        l.add_to_shelf(f.id, &[a1]).unwrap();
    }
    {
        let mut l = b.lib.lock().unwrap();
        let f = l.create_shelf("favourites", None, None).unwrap();
        l.add_to_shelf(f.id, &[b2]).unwrap();
    }
    a.sync(&t);
    b.sync(&t);
    a.sync(&t);
    assert_eq!(a.shelves().len(), 1);
    assert_eq!(b.shelves().len(), 1);
    let on_shelf = |d: &Dev| {
        let l = d.lib.lock().unwrap();
        let s = l.shelves().unwrap()[0].id;
        let q = BookQuery {
            shelf: Some(s),
            ..Default::default()
        };
        l.list_books(&q).unwrap().len()
    };
    // Both devices' books are on the merged shelf (A only has one of them).
    assert_eq!(on_shelf(&b), 2);
    assert_eq!(on_shelf(&a), 1);
}

#[test]
fn books_missing_here_keep_their_data_until_imported() {
    let (_c, t) = cloud();
    let a = device("A");
    let b = device("B");
    let id = a.add_book("h2", "Emma");
    {
        let l = a.lib.lock().unwrap();
        l.set_progress(
            id,
            &ReadingProgress {
                location: "cfi-e".into(),
                fraction: 0.7,
            },
        )
        .unwrap();
        l.save_annotation(id, &highlight("lovely")).unwrap();
    }
    a.sync(&t);
    b.sync(&t);
    // B imports the same file later.
    let b2 = b.add_book("h2", "Emma");
    b.sync(&t);
    let bk = b.lib.lock().unwrap().get_book(b2).unwrap();
    assert_eq!(bk.progress.unwrap().fraction, 0.7);
    assert_eq!(b.notes("h2"), vec!["lovely"]);

    // Removing the book from B doesn't touch A.
    b.lib.lock().unwrap().delete_books(&[b2]);
    b.sync(&t);
    a.sync(&t);
    assert_eq!(a.notes("h2"), vec!["lovely"]);
}

#[test]
fn edits_after_sync_beat_untouched_details() {
    let (_c, t) = cloud();
    let a = device("A");
    let b = device("B");
    a.add_book("h1", "dune (z-lib)");
    a.sync(&t);
    pause();
    let a1 = a.id("h1");
    {
        let mut l = a.lib.lock().unwrap();
        let p = crate::db::MetadataPatch {
            title: Some("Dune".into()),
            tags: Some(vec!["sci-fi".into()]),
            ..Default::default()
        };
        l.update_metadata(a1, &p).unwrap();
        l.set_hidden(&[a1], true).unwrap();
        l.set_finished(&[a1], true).unwrap();
    }
    a.sync(&t);
    // B imports the file fresh, with the file's own title, after A's edit.
    pause();
    let b1 = b.add_book("h1", "dune (z-lib)");
    b.sync(&t);
    let bk = b.lib.lock().unwrap().get_book(b1).unwrap();
    assert_eq!(bk.title, "Dune");
    assert_eq!(bk.tags, vec!["sci-fi"]);
    assert!(bk.hidden);
    assert!(bk.finished_at.is_some());
    // And B's sync didn't push the old title back to A.
    a.sync(&t);
    assert_eq!(a.lib.lock().unwrap().get_book(a1).unwrap().title, "Dune");
}

#[test]
fn quiet_runs_upload_nothing_and_a_wiped_folder_is_refilled() {
    let (c, t) = cloud();
    let a = device("A");
    a.add_book("h1", "Dune");
    assert!(a.sync(&t).uploaded);
    assert!(!a.sync(&t).uploaded);
    std::fs::remove_dir_all(c.path().join("devices")).unwrap();
    assert!(a.sync(&t).uploaded);
}

#[test]
fn three_devices_converge() {
    let (_c, t) = cloud();
    let devs = [device("A"), device("B"), device("C")];
    for (i, d) in devs.iter().enumerate() {
        d.add_book("h1", "Dune");
        let id = d.id("h1");
        d.lib
            .lock()
            .unwrap()
            .save_annotation(id, &highlight(&format!("note {i}")))
            .unwrap();
        pause();
    }
    for _ in 0..2 {
        for d in &devs {
            d.sync(&t);
        }
    }
    for d in &devs {
        assert_eq!(d.notes("h1"), vec!["note 0", "note 1", "note 2"]);
        assert_eq!(d.lib.lock().unwrap().sync_devices().unwrap().len(), 2);
    }
}

#[test]
fn stamps_order_by_time_then_device() {
    assert!(stamp(5, 0, "b") > stamp(4, 9, "z"));
    assert!(stamp(5, 1, "a") > stamp(5, 0, "z"));
    assert_eq!(stamp_device(&stamp(5, 1, "dev1")), "dev1");
    assert_eq!(stamp_ms(&stamp(1234, 1, "x")), 1234);
}

#[test]
fn book_files_travel_and_removed_books_stay_removed() {
    let (c, t) = cloud();
    let a = device("A");
    let b = device("B");
    let src = tempfile::tempdir().unwrap();
    let file = src.path().join("Alpha.txt");
    std::fs::write(&file, "Once upon a time.\n".repeat(200)).unwrap();
    let id = match crate::import::import_file(&mut a.lib.lock().unwrap(), &file) {
        crate::import::ImportOutcome::Added { book } => book.id,
        o => panic!("{o:?}"),
    };
    let hash = a.lib.lock().unwrap().get_book(id).unwrap().file_hash;
    a.lib
        .lock()
        .unwrap()
        .save_annotation(id, &highlight("kept"))
        .unwrap();
    a.sync(&t);
    let scratch = tempfile::tempdir().unwrap();
    let r = sync_files(&a.lib, &t, scratch.path(), |_| {}).unwrap();
    assert_eq!((r.uploaded, r.downloaded), (1, 0));
    assert!(c.path().join(format!("books/{hash}.txt")).exists());
    // Nothing left to upload the second time.
    assert_eq!(
        sync_files(&a.lib, &t, scratch.path(), |_| {})
            .unwrap()
            .uploaded,
        0
    );

    b.sync(&t);
    let r = sync_files(&b.lib, &t, scratch.path(), |_| {}).unwrap();
    assert_eq!((r.uploaded, r.downloaded, r.failed.len()), (0, 1, 0));
    b.sync(&t);
    assert_eq!(b.notes(&hash), vec!["kept"]);

    // Removed on B: not downloaded again, and still on A.
    let bid = b.id(&hash);
    b.lib.lock().unwrap().delete_books(&[bid]);
    b.sync(&t);
    let r = sync_files(&b.lib, &t, scratch.path(), |_| {}).unwrap();
    assert_eq!(r.downloaded, 0);
    assert!(b.lib.lock().unwrap().find_by_hash(&hash).unwrap().is_none());
    a.sync(&t);
    assert_eq!(a.notes(&hash), vec!["kept"]);
}

/// Same audiobook on two devices: the place and a bookmark travel. A third
/// device without it syncs quietly, with book files on too.
#[test]
fn audiobook_place_and_bookmarks_travel_but_not_files() {
    use crate::import::{import_file, ImportOutcome};
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/audio/book.m4b");
    let (c, t) = cloud();
    let (a, b, other) = (device("Desktop"), device("Phone"), device("Tablet"));
    for d in [&a, &b] {
        let o = import_file(&mut d.lib.lock().unwrap(), &file);
        assert!(matches!(o, ImportOutcome::Added { .. }), "{o:?}");
    }
    let book = a
        .lib
        .lock()
        .unwrap()
        .list_books(&BookQuery::default())
        .unwrap()
        .remove(0);
    let hash = book.file_hash.as_str();
    {
        let lib = a.lib.lock().unwrap();
        let place = ReadingProgress {
            location: "t:1500".into(),
            fraction: 0.5,
        };
        lib.set_progress(book.id, &place).unwrap();
        let mark = AnnotationInput {
            kind: "bookmark".into(),
            location: "t:1200".into(),
            note: "good bit".into(),
            chapter: "Closing".into(),
            fraction: Some(0.4),
            ..Default::default()
        };
        lib.save_annotation(book.id, &mark).unwrap();
    }
    a.sync(&t);
    let r = b.sync(&t);
    assert_eq!(r.progress_moves.len(), 1);
    assert_eq!(r.progress_moves[0].to_location.as_deref(), Some("t:1500"));
    {
        let id = b.id(hash);
        let lib = b.lib.lock().unwrap();
        assert_eq!(
            lib.get_book(id).unwrap().progress.unwrap().location,
            "t:1500"
        );
        let marks = lib.annotations(id).unwrap();
        assert_eq!(marks.len(), 1);
        assert_eq!(
            (marks[0].kind.as_str(), marks[0].location.as_str()),
            ("bookmark", "t:1200")
        );
        assert_eq!(
            (marks[0].note.as_str(), marks[0].chapter.as_str()),
            ("good bit", "Closing")
        );
    }

    let scratch = tempfile::tempdir().unwrap();
    let files = |d: &Dev| sync_files(&d.lib, &t, scratch.path(), |_| {}).unwrap();
    assert_eq!(files(&a), FilesReport::default());
    // Even if some other version put one there, it isn't fetched.
    std::fs::create_dir_all(c.path().join("books")).unwrap();
    std::fs::copy(&file, c.path().join(format!("books/{hash}.m4b"))).unwrap();
    other.sync(&t);
    assert_eq!(files(&other), FilesReport::default());
    other.sync(&t);
    assert!(other
        .lib
        .lock()
        .unwrap()
        .find_by_hash(hash)
        .unwrap()
        .is_none());

    // Added there later, it picks up its place.
    import_file(&mut other.lib.lock().unwrap(), &file);
    other.sync(&t);
    let id = other.id(hash);
    let got = other.lib.lock().unwrap().get_book(id).unwrap();
    assert_eq!(got.progress.unwrap().location, "t:1500");
}

fn place(ms: i64) -> ReadingProgress {
    ReadingProgress {
        location: format!("t:{ms}"),
        fraction: ms as f64 / 36_000_000.0,
    }
}

impl Dev {
    fn put(&self, ms: i64) {
        let id = self.id("h1");
        self.lib
            .lock()
            .unwrap()
            .set_progress(id, &place(ms))
            .unwrap();
    }

    fn book(&self) -> crate::Book {
        let id = self.id("h1");
        self.lib.lock().unwrap().get_book(id).unwrap()
    }

    fn location(&self) -> String {
        self.book().progress.unwrap().location
    }
}

/// The phone's player saved a place while the app was closed. The desktop
/// played on after that. Opening the phone app must not undo the desktop's.
#[test]
fn a_place_saved_earlier_does_not_beat_a_newer_one() {
    for synced_first in [false, true] {
        let (_c, t) = cloud();
        let (phone, desk) = (device("Phone"), device("Desktop"));
        phone.add_book("h1", "Dune");
        desk.add_book("h1", "Dune");
        phone.put(100_000);
        phone.sync(&t);
        desk.sync(&t);
        pause();
        let saved_at = wall_ms();
        pause();
        desk.put(9_000_000);
        desk.sync(&t);
        pause();

        if synced_first {
            phone.sync(&t);
        }
        let id = phone.id("h1");
        let written = phone
            .lib
            .lock()
            .unwrap()
            .set_progress_at(id, &place(36_000_000), saved_at, true)
            .unwrap();
        assert_eq!(written, !synced_first);
        phone.sync(&t);
        desk.sync(&t);
        phone.sync(&t);
        for d in [&phone, &desk] {
            assert_eq!(d.location(), "t:9000000");
        }
        // The finished mark carries its own time too.
        if !synced_first {
            let at = desk.book().finished_at.unwrap();
            assert_eq!(rfc3339_ms(&at), Some(saved_at));
        }

        // Listening after that does win.
        pause();
        let later = wall_ms();
        let lib = phone.lib.lock().unwrap();
        assert!(lib
            .set_progress_at(id, &place(9_500_000), later, false)
            .unwrap());
        drop(lib);
        phone.sync(&t);
        desk.sync(&t);
        assert_eq!(desk.location(), "t:9500000");
    }
}

/// 30 seconds is under 0.1% of ten hours, but a loaded player has to hear it.
#[test]
fn small_moves_in_long_audiobooks_are_reported() {
    let (_c, t) = cloud();
    let (a, b) = (device("Desktop"), device("Phone"));
    a.add_book("h1", "Dune");
    b.add_book("h1", "Dune");
    a.put(3_600_000);
    a.sync(&t);
    b.sync(&t);
    for (to, moves) in [(3_630_000, 1), (3_630_400, 0)] {
        pause();
        a.put(to);
        a.sync(&t);
        let r = b.sync(&t);
        assert_eq!(r.progress_moves.len(), moves, "{to}");
        assert_eq!(b.location(), format!("t:{to}"));
    }
}
