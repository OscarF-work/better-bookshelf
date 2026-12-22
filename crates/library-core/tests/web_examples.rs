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

fn page(ext: &str, body: &[u8], ct: &str, url: &str, book: bool) -> library_core::sources::Feed {
    let m = manifest(ext);
    if book {
        web::parse_book(body, ct, url, m.book.as_ref().unwrap()).unwrap()
    } else {
        web::parse_results(body, ct, url, m.results.as_ref().unwrap(), true).unwrap()
    }
}

#[test]
fn librivox() {
    let ext = include_str!("../../../docs/examples/librivox-audiobooks.json");
    let f = page(
        ext,
        include_bytes!("fixtures/web/lv-search.xml"),
        "application/xml",
        "https://librivox.org/api/feed/audiobooks/?title=christmas+carol",
        false,
    );
    // The feed's fourth recording is unfinished: it has no page or files yet.
    assert_eq!(f.entries.len(), 3);
    let e = &f.entries[0];
    assert_eq!(e.title, "Christmas Carol");
    assert_eq!(e.authors, vec!["Dickens"]);
    assert_eq!(
        e.navigation.as_deref(),
        Some("https://librivox.org/a-christmas-carol-by-charles-dickens/#bookshelf-book")
    );
    assert!(e.thumbnail.as_deref().unwrap().ends_with("_thumb.jpg"));
    assert!(!f.entries[1].summary.as_deref().unwrap().contains("<br>"));

    let url = "https://librivox.org/a-christmas-carol-by-charles-dickens/";
    let f = page(
        ext,
        include_bytes!("fixtures/web/lv-book.html"),
        "text/html",
        url,
        true,
    );
    let e = &f.entries[0];
    assert_eq!(e.title, "A Christmas Carol");
    assert!(e.acquisitions[0]
        .url
        .ends_with("ChristmasCarol_librivox.m4b"));
    assert_eq!(e.acquisitions[1].mime, "application/zip");
    assert!(e
        .acquisitions
        .iter()
        .all(|a| a.format == Some(Format::Audio)));

    // A long book comes in several M4B parts, so the whole zip goes first.
    let f = page(
        ext,
        include_bytes!("fixtures/web/lv-long.html"),
        "text/html",
        url,
        true,
    );
    let a = &f.entries[0].acquisitions;
    assert_eq!(a.len(), 5);
    assert_eq!(a[0].mime, "application/zip");
}

#[test]
fn internet_archive() {
    let ext = include_str!("../../../docs/examples/internet-archive-audiobooks.json");
    let f = page(
        ext,
        include_bytes!("fixtures/web/ia-search.xml"),
        "text/xml;charset=UTF-8",
        "https://archive.org/advancedsearch.php",
        false,
    );
    assert_eq!(f.entries.len(), 3);
    assert_eq!(f.entries[0].title, "The Adventures of Sherlock Holmes");
    assert_eq!(
        f.entries[0].navigation.as_deref(),
        Some("https://archive.org/details/adventures_holmes#bookshelf-book")
    );
    let f = page(
        ext,
        include_bytes!("fixtures/web/ia-book.html"),
        "text/html",
        "https://archive.org/details/christmascarol_2210_librivox",
        true,
    );
    let e = &f.entries[0];
    assert_eq!(e.title, "A Christmas Carol (Version 13)");
    assert_eq!(e.authors, vec!["Charles Dickens"]);
    assert_eq!(
        e.acquisitions.len(),
        2,
        "one M4B and one zip, not every file"
    );
    assert_eq!(
        e.acquisitions[0].url,
        "https://archive.org/download/christmascarol_2210_librivox/ChristmasCarol13_librivox.m4b"
    );
}

#[test]
fn storynory() {
    let ext = include_str!("../../../docs/examples/storynory-audiobooks.json");
    let f = page(
        ext,
        include_bytes!("fixtures/web/sn-search.html"),
        "text/html",
        "https://www.storynory.com/search/?q=princess",
        false,
    );
    assert_eq!(f.entries.len(), 4);
    assert_eq!(f.entries[0].title, "The Princess and the Pea");
    let f = page(
        ext,
        include_bytes!("fixtures/web/sn-book.html"),
        "text/html",
        "https://www.storynory.com/the-princess-and-the-pea/",
        true,
    );
    let e = &f.entries[0];
    assert_eq!(e.title, "The Princess and the Pea");
    assert_eq!(e.acquisitions.len(), 1);
    assert_eq!(e.acquisitions[0].mime, "audio/mpeg");
    assert_eq!(e.acquisitions[0].format, Some(Format::Audio));
}
