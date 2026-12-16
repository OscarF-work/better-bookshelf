//! Sync two libraries through a real WebDAV server. Runs only when
//! `BB_WEBDAV_URL`, `BB_WEBDAV_USER` and `BB_WEBDAV_PASS` are set, e.g.
//! against a throwaway `wsgidav` or Nextcloud.

use std::path::Path;
use std::sync::Mutex;

use library_core::sync::{sync, WebDavTransport};
use library_core::{AnnotationInput, BookMetadata, Format, Library, ReadingProgress};

#[test]
fn two_devices_sync_over_webdav() {
    let (Ok(url), Ok(user), Ok(pass)) = (
        std::env::var("BB_WEBDAV_URL"),
        std::env::var("BB_WEBDAV_USER"),
        std::env::var("BB_WEBDAV_PASS"),
    ) else {
        eprintln!("BB_WEBDAV_URL not set; skipping");
        return;
    };
    let folder = format!(
        "{}/Better Bookshelf {}",
        url.trim_end_matches('/'),
        std::process::id()
    );
    let t = WebDavTransport::new(&folder, &user, &pass).unwrap();
    t.check().unwrap();
    assert!(WebDavTransport::new(&folder, &user, "wrong")
        .unwrap()
        .check()
        .is_err());

    let dirs = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
    let libs: Vec<Mutex<Library>> = dirs
        .iter()
        .map(|d| {
            let mut l = Library::open(d.path()).unwrap();
            let meta = BookMetadata {
                title: Some("Dune".into()),
                ..Default::default()
            };
            l.insert_book(&meta, Format::Epub, Path::new("/x/d.epub"), "h1", 1)
                .unwrap();
            Mutex::new(l)
        })
        .collect();
    {
        let l = libs[0].lock().unwrap();
        l.set_progress(
            1,
            &ReadingProgress {
                location: "cfi".into(),
                fraction: 0.4,
            },
        )
        .unwrap();
        let a = AnnotationInput {
            kind: "highlight".into(),
            location: "cfi-x".into(),
            note: "over webdav".into(),
            ..Default::default()
        };
        l.save_annotation(1, &a).unwrap();
    }
    let r0 = sync(&libs[0], &t).unwrap();
    assert!(r0.uploaded);
    let r1 = sync(&libs[1], &t).unwrap();
    assert!(r1.received > 0);
    let l = libs[1].lock().unwrap();
    assert_eq!(l.get_book(1).unwrap().progress.unwrap().fraction, 0.4);
    assert_eq!(l.annotations(1).unwrap()[0].note, "over webdav");
    drop(l);
    // Nothing changed: the etag check skips the download and nothing is uploaded.
    let again = sync(&libs[1], &t).unwrap();
    assert!(!again.uploaded);
    assert_eq!(again.received, 0);
}
