//! Sync two libraries through a stand-in for the Google Drive API. Runs only
//! when `BB_GDRIVE_MOCK` names the stand-in's base URL (a small Python server
//! that accepts refresh token `r1` and hands out access token `tok123`).

use std::sync::Mutex;

use library_core::sync::gdrive::Client;
use library_core::sync::{sync, sync_files, GDriveTransport, Transport};
use library_core::{AnnotationInput, Library};

#[test]
fn two_devices_sync_over_drive_api() {
    let Ok(base) = std::env::var("BB_GDRIVE_MOCK") else {
        eprintln!("BB_GDRIVE_MOCK not set; skipping");
        return;
    };
    let client = Client {
        id: "cid".into(),
        secret: "s".into(),
    };
    let t = || GDriveTransport::new(client.clone(), "r1").with_base(&base);
    let bad = GDriveTransport::new(client.clone(), "nope").with_base(&base);
    assert!(bad.list("devices").is_err());

    let src = tempfile::tempdir().unwrap();
    let file = src.path().join("Alpha.txt");
    std::fs::write(&file, "Once upon a time.\n".repeat(300)).unwrap();
    let dirs = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
    let a = Mutex::new(Library::open(dirs[0].path()).unwrap());
    let b = Mutex::new(Library::open(dirs[1].path()).unwrap());
    let id = match library_core::import::import_file(&mut a.lock().unwrap(), &file) {
        library_core::import::ImportOutcome::Added { book } => book.id,
        o => panic!("{o:?}"),
    };
    let note = AnnotationInput {
        kind: "highlight".into(),
        location: "cfi".into(),
        note: "via drive".into(),
        ..Default::default()
    };
    a.lock().unwrap().save_annotation(id, &note).unwrap();

    let ta = t();
    assert!(sync(&a, &ta).unwrap().uploaded);
    let scratch = tempfile::tempdir().unwrap();
    assert_eq!(
        sync_files(&a, &ta, scratch.path(), |_| {})
            .unwrap()
            .uploaded,
        1
    );
    // Overwriting an existing file goes through the update path.
    a.lock().unwrap().set_sync_device_name("Desk").unwrap();
    a.lock().unwrap().mark_opened(id).unwrap();
    assert!(sync(&a, &ta).unwrap().uploaded);

    let tb = t();
    sync(&b, &tb).unwrap();
    let r = sync_files(&b, &tb, scratch.path(), |_| {}).unwrap();
    assert_eq!(r.downloaded, 1, "{:?}", r.failed);
    sync(&b, &tb).unwrap();
    let l = b.lock().unwrap();
    let bid = l.list_books(&Default::default()).unwrap()[0].id;
    assert_eq!(l.annotations(bid).unwrap()[0].note, "via drive");
    assert_eq!(l.sync_devices().unwrap()[0].name, "Desk");
}
