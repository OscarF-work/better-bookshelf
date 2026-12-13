//! A tiny namespace-agnostic XML tree, enough for OPF and FB2 metadata.

use std::collections::HashMap;

use quick_xml::events::{BytesStart, Event};
use quick_xml::Reader;

use crate::error::{Error, Result};

#[derive(Debug, Default, Clone)]
pub struct Element {
    /// Local name without namespace prefix, e.g. `title` for `dc:title`.
    pub name: String,
    /// Attributes keyed by local name (prefix stripped).
    pub attrs: HashMap<String, String>,
    pub text: String,
    pub children: Vec<Element>,
}

impl Element {
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs.get(name).map(String::as_str)
    }

    pub fn child(&self, name: &str) -> Option<&Element> {
        self.children.iter().find(|c| c.name == name)
    }

    pub fn children_named<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Element> + 'a {
        self.children.iter().filter(move |c| c.name == name)
    }

    /// Depth-first search for descendants with the given local name.
    pub fn descendants<'a>(&'a self, name: &'a str) -> Vec<&'a Element> {
        let mut out = Vec::new();
        let mut stack: Vec<&Element> = self.children.iter().rev().collect();
        while let Some(e) = stack.pop() {
            if e.name == name {
                out.push(e);
            }
            stack.extend(e.children.iter().rev());
        }
        out
    }

    /// Text of this element and all descendants, whitespace-collapsed.
    pub fn deep_text(&self) -> String {
        let mut s = String::new();
        collect_text(self, &mut s);
        collapse_ws(&s)
    }

    pub fn trimmed_text(&self) -> Option<String> {
        let t = collapse_ws(&self.text);
        (!t.is_empty()).then_some(t)
    }
}

fn collect_text(e: &Element, out: &mut String) {
    out.push_str(&e.text);
    for c in &e.children {
        out.push(' ');
        collect_text(c, out);
    }
}

pub fn collapse_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn local(name: &[u8]) -> String {
    let n = String::from_utf8_lossy(name);
    match n.rsplit_once(':') {
        Some((_, l)) => l.to_string(),
        None => n.into_owned(),
    }
}

fn start(e: &BytesStart) -> Element {
    let mut el = Element {
        name: local(e.name().as_ref()),
        ..Default::default()
    };
    for a in e.attributes().flatten() {
        let key = local(a.key.as_ref());
        let val = a
            .unescape_value()
            .map(|v| v.into_owned())
            .unwrap_or_else(|_| String::from_utf8_lossy(&a.value).into_owned());
        el.attrs.insert(key, val);
    }
    el
}

/// Deepest element nesting accepted; deeper documents are rejected.
pub const MAX_DEPTH: usize = 256;
/// Most elements accepted in one document.
pub const MAX_NODES: usize = 500_000;

/// Parse a document and return its root element.
pub fn parse(xml: &str) -> Result<Element> {
    let mut reader = Reader::from_str(xml);
    let mut stack: Vec<Element> = vec![Element::default()];
    let mut nodes = 0usize;
    loop {
        let ev = reader.read_event()?;
        if matches!(ev, Event::Start(_) | Event::Empty(_)) {
            nodes += 1;
            if nodes > MAX_NODES {
                return Err(Error::Xml(format!("more than {MAX_NODES} elements")));
            }
        }
        match ev {
            Event::Start(e) => {
                // stack[0] is the synthetic document node.
                if stack.len() > MAX_DEPTH {
                    return Err(Error::Xml(format!(
                        "elements nested deeper than {MAX_DEPTH}"
                    )));
                }
                stack.push(start(&e));
            }
            Event::Empty(e) => {
                if stack.len() > MAX_DEPTH {
                    return Err(Error::Xml(format!(
                        "elements nested deeper than {MAX_DEPTH}"
                    )));
                }
                let el = start(&e);
                if let Some(parent) = stack.last_mut() {
                    parent.children.push(el);
                }
            }
            Event::End(_) => {
                if stack.len() > 1 {
                    let el = stack.pop().expect("stack has more than one element");
                    if let Some(parent) = stack.last_mut() {
                        parent.children.push(el);
                    }
                }
            }
            Event::Text(t) => {
                if let Some(cur) = stack.last_mut() {
                    let s = t
                        .unescape()
                        .map(|c| c.into_owned())
                        .unwrap_or_else(|_| String::from_utf8_lossy(&t).into_owned());
                    cur.text.push_str(&s);
                }
            }
            Event::CData(t) => {
                if let Some(cur) = stack.last_mut() {
                    cur.text.push_str(&String::from_utf8_lossy(&t));
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    // Unclosed tags: fold them into their parents.
    while stack.len() > 1 {
        let el = stack.pop().expect("stack has more than one element");
        if let Some(parent) = stack.last_mut() {
            parent.children.push(el);
        }
    }
    let doc = stack.pop().unwrap_or_default();
    doc.children
        .into_iter()
        .next()
        .ok_or_else(|| Error::Xml("document has no root element".into()))
}

/// Decode bytes as UTF-8, dropping a BOM, falling back to lossy decoding.
pub fn decode(bytes: &[u8]) -> String {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    String::from_utf8_lossy(bytes).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn depth_limit() {
        let ok = format!("{}{}", "<a>".repeat(MAX_DEPTH), "</a>".repeat(MAX_DEPTH));
        assert!(parse(&ok).is_ok());
        let deep = format!(
            "{}{}",
            "<a>".repeat(MAX_DEPTH + 1),
            "</a>".repeat(MAX_DEPTH + 1)
        );
        assert!(matches!(parse(&deep), Err(Error::Xml(_))));
        let deep_empty = format!(
            "{}<b/>{}",
            "<a>".repeat(MAX_DEPTH),
            "</a>".repeat(MAX_DEPTH)
        );
        assert!(matches!(parse(&deep_empty), Err(Error::Xml(_))));
    }
}
