//! Comic book archives (.cbz). Metadata comes from ComicInfo.xml when present;
//! the cover is the first image in natural sort order.

use std::fs::File;
use std::io::Read;
use std::path::Path;

use zip::ZipArchive;

use super::xml::{self, Element};
use crate::error::Result;
use crate::model::BookMetadata;

pub fn metadata(path: &Path) -> Result<BookMetadata> {
    let mut zip = ZipArchive::new(File::open(path)?)?;
    let names: Vec<String> = (0..zip.len())
        .filter_map(|i| zip.by_index(i).ok().map(|f| f.name().to_string()))
        .collect();
    let mut meta = BookMetadata::default();

    if let Some(ci) = names.iter().find(|n| {
        n.rsplit('/')
            .next()
            .is_some_and(|b| b.eq_ignore_ascii_case("ComicInfo.xml"))
    }) {
        let mut buf = Vec::new();
        zip.by_name(ci)?.read_to_end(&mut buf)?;
        if let Ok(root) = xml::parse(&xml::decode(&buf)) {
            let t = |n: &str| root.child(n).and_then(Element::trimmed_text);
            meta.title = t("Title");
            meta.series = t("Series");
            meta.series_index = t("Number").and_then(|n| n.parse().ok());
            meta.publisher = t("Publisher");
            meta.description = t("Summary");
            meta.language = t("LanguageISO");
            meta.authors = ["Writer", "Penciller"]
                .iter()
                .filter_map(|n| t(n))
                .flat_map(|s| {
                    s.split(',')
                        .map(|a| a.trim().to_string())
                        .collect::<Vec<_>>()
                })
                .collect();
            if meta.title.is_none() {
                if let (Some(s), Some(n)) = (&meta.series, t("Number")) {
                    meta.title = Some(format!("{s} #{n}"));
                }
            }
        }
    }

    let mut images: Vec<&String> = names
        .iter()
        .filter(|n| !n.ends_with('/') && super::image_ext(n).is_some() && !n.contains("__MACOSX"))
        .collect();
    images.sort_by(|a, b| natural_cmp(a, b));
    if let Some(first) = images.first() {
        let mut buf = Vec::new();
        zip.by_name(first)?.read_to_end(&mut buf)?;
        let ext = super::image_ext(first).unwrap_or("jpg");
        meta.cover = Some((buf, ext.to_string()));
    }
    Ok(meta)
}

/// Compare strings so that "page2" < "page10".
pub(crate) fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let (mut a, mut b) = (a.as_bytes(), b.as_bytes());
    loop {
        match (a.first(), b.first()) {
            (None, None) => return std::cmp::Ordering::Equal,
            (None, _) => return std::cmp::Ordering::Less,
            (_, None) => return std::cmp::Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let na = a.iter().take_while(|c| c.is_ascii_digit()).count();
                let nb = b.iter().take_while(|c| c.is_ascii_digit()).count();
                let ta = trim_zeros(&a[..na]);
                let tb = trim_zeros(&b[..nb]);
                let ord = ta.len().cmp(&tb.len()).then_with(|| ta.cmp(tb));
                if ord != std::cmp::Ordering::Equal {
                    return ord;
                }
                a = &a[na..];
                b = &b[nb..];
            }
            (Some(x), Some(y)) => {
                let ord = x.to_ascii_lowercase().cmp(&y.to_ascii_lowercase());
                if ord != std::cmp::Ordering::Equal {
                    return ord;
                }
                a = &a[1..];
                b = &b[1..];
            }
        }
    }
}

fn trim_zeros(d: &[u8]) -> &[u8] {
    let n = d.iter().take_while(|c| **c == b'0').count();
    &d[n.min(d.len().saturating_sub(1))..]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn natural_order() {
        let mut v = vec!["p10.jpg", "p2.jpg", "P1.jpg", "p02a.jpg"];
        v.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(v, vec!["P1.jpg", "p2.jpg", "p02a.jpg", "p10.jpg"]);
    }
}
