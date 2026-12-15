//! The example web extensions in docs/examples, checked against saved copies
//! of the real pages they read.

use library_core::formats::Format;
use library_core::sources::web;
use library_core::sources::SourceManifest;

fn manifest(text: &str) -> SourceManifest {
    SourceManifest::from_json(text).expect("example manifest is valid")
}

#[test]
fn standard_ebooks_website() {
    let m = manifest(include_str!(
        "../../../docs/examples/standard-ebooks-web.json"
    ));
    let results = web::parse_results(
        include_bytes!("fixtures/web/se-search.html"),
        "text/html; charset=utf-8",
        "https://standardebooks.org/ebooks?query=austen",
        m.results.as_ref().unwrap(),
        true,
    )
    .unwrap();
    assert!(results.entries.len() >= 5, "{}", results.entries.len());
    let mp = results
        .entries
        .iter()
        .find(|e| e.title == "Mansfield Park")
        .expect("Mansfield Park is in the results");
    assert_eq!(mp.authors, vec!["Jane Austen"]);
    assert_eq!(
        mp.navigation.as_deref(),
        Some("https://standardebooks.org/ebooks/jane-austen/mansfield-park#bookshelf-book")
    );
    assert!(mp.thumbnail.as_deref().unwrap().ends_with("cover@2x.jpg"));
    assert_eq!(results.next, None, "one page of results");

    let book = web::parse_book(
        include_bytes!("fixtures/web/se-book.html"),
        "text/html; charset=utf-8",
        "https://standardebooks.org/ebooks/jane-austen/mansfield-park",
        m.book.as_ref().unwrap(),
    )
    .unwrap();
    let e = &book.entries[0];
    assert_eq!(e.title, "Mansfield Park");
    assert_eq!(e.authors, vec!["Jane Austen"]);
    assert!(e.summary.is_some());
    assert!(e.thumbnail.is_some());
    assert_eq!(e.acquisitions[0].format, Some(Format::Epub));
    assert_eq!(
        e.acquisitions[0].url,
        "https://standardebooks.org/ebooks/jane-austen/mansfield-park/downloads/jane-austen_mansfield-park.epub"
    );
    assert!(e
        .acquisitions
        .iter()
        .any(|a| a.format == Some(Format::Azw3)));
}

#[test]
fn gutenberg_website() {
    let m = manifest(include_str!("../../../docs/examples/gutenberg-web.json"));
    let results = web::parse_results(
        include_bytes!("fixtures/web/pg-search.html"),
        "text/html; charset=utf-8",
        "https://www.gutenberg.org/ebooks/search/?query=austen",
        m.results.as_ref().unwrap(),
        true,
    )
    .unwrap();
    assert_eq!(results.entries.len(), 25);
    let first = &results.entries[0];
    assert_eq!(first.title, "Pride and Prejudice");
    assert_eq!(first.authors, vec!["Jane Austen"]);
    assert_eq!(
        first.navigation.as_deref(),
        Some("https://www.gutenberg.org/ebooks/1342#bookshelf-book")
    );
    assert_eq!(
        results.next.as_deref(),
        Some("https://www.gutenberg.org/ebooks/search/?query=austen&start_index=26")
    );

    let book = web::parse_book(
        include_bytes!("fixtures/web/pg-book.html"),
        "text/html; charset=utf-8",
        "https://www.gutenberg.org/ebooks/1342",
        m.book.as_ref().unwrap(),
    )
    .unwrap();
    let e = &book.entries[0];
    assert_eq!(e.title, "Pride and Prejudice");
    assert_eq!(e.authors, vec!["Austen, Jane, 1775-1817"]);
    assert_eq!(
        e.acquisitions[0].url,
        "https://www.gutenberg.org/ebooks/1342.epub3.images"
    );
    assert_eq!(e.acquisitions[0].format, Some(Format::Epub));
    assert!(e.acquisitions.iter().any(|a| a.format == Some(Format::Txt)));
}
