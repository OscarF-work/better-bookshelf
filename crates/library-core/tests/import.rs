use std::io::Write;
use std::path::Path;

use library_core::db::{BookQuery, MetadataPatch, SortBy};
use library_core::import::{import_file, scan_folder, ImportOutcome};
use library_core::{Format, Library, ReadingProgress};

fn write_epub(path: &Path, title: &str, author: &str) {
    let f = std::fs::File::create(path).unwrap();
    let mut z = zip::ZipWriter::new(f);
    let stored: zip::write::SimpleFileOptions =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    z.start_file("mimetype", stored).unwrap();
    z.write_all(b"application/epub+zip").unwrap();
    z.start_file("META-INF/container.xml", stored).unwrap();
    z.write_all(br#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#).unwrap();
    z.start_file("OEBPS/content.opf", stored).unwrap();
    write!(z, r#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="2.0"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:opf="http://www.idpf.org/2007/opf"><dc:title>{title}</dc:title><dc:creator opf:role="aut">{author}</dc:creator><dc:language>en</dc:language><meta name="cover" content="cov"/></metadata><manifest><item id="cov" href="cover.png" media-type="image/png"/><item id="ch1" href="ch1.xhtml" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="ch1"/></spine></package>"#).unwrap();
    z.start_file("OEBPS/cover.png", stored).unwrap();
    z.write_all(b"\x89PNG\r\n\x1a\nfake").unwrap();
    z.start_file("OEBPS/ch1.xhtml", stored).unwrap();
    z.write_all(b"<html xmlns=\"http://www.w3.org/1999/xhtml\"><body><p>Hello.</p></body></html>")
        .unwrap();
    z.finish().unwrap();
}

#[test]
fn import_list_search_progress_delete() {
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("incoming");
    std::fs::create_dir_all(src.join("nested")).unwrap();
    write_epub(&src.join("one.epub"), "The First Book", "Jane Doe");
    write_epub(&src.join("nested/two.epub"), "Another Story", "Alan Zed");
    std::fs::write(src.join("notes.txt"), "plain text book").unwrap();
    std::fs::write(src.join("ignore.jpg"), "x").unwrap();

    let mut lib = Library::open(tmp.path().join("lib")).unwrap();
    let files = scan_folder(&src);
    assert_eq!(files.len(), 3);

    let mut ids = Vec::new();
    for f in &files {
        match import_file(&mut lib, f) {
            ImportOutcome::Added { book } => ids.push(book.id),
            other => panic!("unexpected {other:?}"),
        }
    }
    // Re-importing the same file is detected as a duplicate.
    assert!(matches!(
        import_file(&mut lib, &src.join("one.epub")),
        ImportOutcome::Duplicate { .. }
    ));

    let all = lib
        .list_books(&BookQuery {
            sort: SortBy::Title,
            ..Default::default()
        })
        .unwrap();
    let titles: Vec<_> = all.iter().map(|b| b.title.as_str()).collect();
    assert_eq!(titles, vec!["Another Story", "The First Book", "notes"]);

    let first = all.iter().find(|b| b.title == "The First Book").unwrap();
    assert_eq!(first.authors, vec!["Jane Doe"]);
    assert_eq!(first.format, Format::Epub);
    assert!(Path::new(&first.path).starts_with(lib.root()));
    assert!(Path::new(first.cover_path.as_ref().unwrap()).exists());

    let found = lib
        .list_books(&BookQuery {
            search: Some("zed".into()),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].title, "Another Story");

    let edited = lib
        .update_metadata(
            first.id,
            &MetadataPatch {
                tags: Some(vec!["fiction".into()]),
                series: Some("Saga".into()),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(edited.tags, vec!["fiction"]);
    let tagged = lib
        .list_books(&BookQuery {
            tag: Some("fiction".into()),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(tagged.len(), 1);

    lib.set_progress(
        first.id,
        &ReadingProgress {
            location: "epubcfi(/6/2)".into(),
            fraction: 0.4,
        },
    )
    .unwrap();
    let recent = lib
        .list_books(&BookQuery {
            sort: SortBy::RecentlyOpened,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(recent[0].id, first.id);
    assert_eq!(recent[0].progress.as_ref().unwrap().fraction, 0.4);

    let path = first.path.clone();
    lib.delete_book(first.id).unwrap();
    assert!(!Path::new(&path).exists());
    assert_eq!(lib.list_books(&BookQuery::default()).unwrap().len(), 2);
}
