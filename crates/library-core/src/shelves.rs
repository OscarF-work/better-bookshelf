//! User shelves and the bulk actions the library's multi-select uses.
//!
//! A shelf is a collection, not a folder: a book can be on any number of
//! shelves, and removing it from one leaves the book (and its other shelves)
//! alone. "Move" is remove-from-one plus add-to-another.
//!
//! Shelves nest: a shelf can hold sub-shelves as well as books. Names are
//! unique among siblings, a shelf can't be moved inside itself, and deleting
//! a shelf moves its sub-shelves up a level.

use rusqlite::{params, OptionalExtension};

use crate::db::now;
use crate::error::{Error, Result};
use crate::model::{SeriesAssign, Shelf};
use crate::Library;

/// Longest shelf name kept, in characters.
const MAX_NAME: usize = 80;

fn no_shelf() -> Error {
    Error::Invalid("that shelf no longer exists".into())
}

fn clean_name(name: &str) -> Result<String> {
    let name: String = name.split_whitespace().collect::<Vec<_>>().join(" ");
    if name.is_empty() {
        return Err(Error::Invalid("a shelf needs a name".into()));
    }
    Ok(name.chars().take(MAX_NAME).collect())
}

/// Only `#rrggbb` colours, so nothing else ends up in a style attribute.
fn clean_color(color: Option<&str>) -> Result<Option<String>> {
    match color.map(str::trim).filter(|c| !c.is_empty()) {
        None => Ok(None),
        Some(c)
            if c.len() == 7
                && c.starts_with('#')
                && c[1..].chars().all(|x| x.is_ascii_hexdigit()) =>
        {
            Ok(Some(c.to_ascii_lowercase()))
        }
        Some(c) => Err(Error::Invalid(format!("not a colour: {c}"))),
    }
}

/// Order shelves depth-first: each shelf, then its sub-shelves, siblings by
/// position. A shelf whose parent is missing is treated as top level.
fn tree_order(mut flat: Vec<Shelf>) -> Vec<Shelf> {
    flat.sort_by_key(|s| (s.position, s.id));
    let ids: std::collections::HashSet<i64> = flat.iter().map(|s| s.id).collect();
    for s in &mut flat {
        if s.parent_id.is_some_and(|p| !ids.contains(&p)) {
            s.parent_id = None;
        }
    }
    let mut out = Vec::with_capacity(flat.len());
    let mut seen = std::collections::HashSet::new();
    fn walk(
        parent: Option<i64>,
        depth: i64,
        flat: &[Shelf],
        out: &mut Vec<Shelf>,
        seen: &mut std::collections::HashSet<i64>,
    ) {
        for s in flat.iter().filter(|s| s.parent_id == parent) {
            if seen.insert(s.id) {
                out.push(Shelf { depth, ..s.clone() });
                walk(Some(s.id), depth + 1, flat, out, seen);
            }
        }
    }
    walk(None, 0, &flat, &mut out, &mut seen);
    // A cycle can't be made through this API; if a database has one anyway,
    // show those shelves at the top level rather than lose them.
    for s in &flat {
        if !seen.contains(&s.id) {
            seen.insert(s.id);
            out.push(Shelf {
                depth: 0,
                parent_id: None,
                ..s.clone()
            });
        }
    }
    out
}

impl Library {
    pub(crate) fn shelves_for(&self, book_id: i64) -> Result<Vec<i64>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT s.id FROM shelf_books sb JOIN shelves s ON s.id = sb.shelf_id
             WHERE sb.book_id = ?1 ORDER BY s.position, s.id",
        )?;
        let ids = stmt
            .query_map([book_id], |r| r.get(0))?
            .collect::<std::result::Result<Vec<i64>, _>>()?;
        Ok(ids)
    }

    /// All shelves, depth-first in the user's order (each shelf followed by
    /// its sub-shelves), with how many visible books each holds.
    pub fn shelves(&self) -> Result<Vec<Shelf>> {
        let mut stmt = self.conn.prepare(
            "WITH RECURSIVE sub(root, id) AS (
                SELECT id, id FROM shelves
                UNION SELECT sub.root, c.id FROM shelves c JOIN sub ON c.parent_id = sub.id
             )
             SELECT s.id, s.name, s.color, s.position, s.parent_id,
                (SELECT COUNT(*) FROM shelf_books sb JOIN books b ON b.id = sb.book_id
                 WHERE sb.shelf_id = s.id AND b.hidden = 0),
                (SELECT COUNT(DISTINCT sb.book_id) FROM sub
                 JOIN shelf_books sb ON sb.shelf_id = sub.id
                 JOIN books b ON b.id = sb.book_id AND b.hidden = 0
                 WHERE sub.root = s.id)
             FROM shelves s",
        )?;
        let v = stmt
            .query_map([], |r| {
                Ok(Shelf {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    color: r.get(2)?,
                    position: r.get(3)?,
                    parent_id: r.get(4)?,
                    depth: 0,
                    count: r.get(5)?,
                    total: r.get(6)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(tree_order(v))
    }

    pub fn shelf(&self, id: i64) -> Result<Shelf> {
        self.shelves()?
            .into_iter()
            .find(|s| s.id == id)
            .ok_or_else(no_shelf)
    }

    /// The shelf and every shelf inside it, at any depth.
    pub fn shelf_and_descendants(&self, id: i64) -> Result<Vec<i64>> {
        let mut stmt = self.conn.prepare_cached(
            "WITH RECURSIVE sub(id) AS (SELECT ?1
                UNION SELECT c.id FROM shelves c JOIN sub ON c.parent_id = sub.id)
             SELECT id FROM sub",
        )?;
        let ids = stmt
            .query_map([id], |r| r.get(0))?
            .collect::<std::result::Result<Vec<i64>, _>>()?;
        Ok(ids)
    }

    fn parent_of(&self, id: i64) -> Result<Option<i64>> {
        self.conn
            .query_row("SELECT parent_id FROM shelves WHERE id = ?1", [id], |r| {
                r.get(0)
            })
            .optional()?
            .ok_or_else(no_shelf)
    }

    /// Names are unique among shelves with the same parent, ignoring case.
    fn name_taken(&self, name: &str, parent: Option<i64>, except: Option<i64>) -> Result<bool> {
        let id: Option<i64> = self
            .conn
            .query_row(
                "SELECT id FROM shelves WHERE lower(name) = lower(?1)
                 AND parent_id IS ?2 AND id IS NOT ?3",
                params![name, parent, except],
                |r| r.get(0),
            )
            .optional()?;
        Ok(id.is_some())
    }

    fn taken_error(&self, name: &str, parent: Option<i64>) -> Error {
        match parent.and_then(|p| self.shelf(p).ok()) {
            Some(p) => Error::Invalid(format!("{} already has a shelf called {name}", p.name)),
            None => Error::Invalid(format!("there is already a shelf called {name}")),
        }
    }

    /// Add a shelf at the end of the top level, or of `parent`'s sub-shelves.
    pub fn create_shelf(
        &self,
        name: &str,
        color: Option<&str>,
        parent: Option<i64>,
    ) -> Result<Shelf> {
        let name = clean_name(name)?;
        let color = clean_color(color)?;
        if let Some(p) = parent {
            self.parent_of(p)?;
        }
        if self.name_taken(&name, parent, None)? {
            return Err(self.taken_error(&name, parent));
        }
        self.conn.execute(
            "INSERT INTO shelves (name, color, position, created_at, parent_id)
             VALUES (?1, ?2, (SELECT COALESCE(MAX(position), -1) + 1 FROM shelves
                              WHERE parent_id IS ?4), ?3, ?4)",
            params![name, color, now(), parent],
        )?;
        self.shelf(self.conn.last_insert_rowid())
    }

    pub fn rename_shelf(&self, id: i64, name: &str) -> Result<Shelf> {
        let name = clean_name(name)?;
        let parent = self.parent_of(id)?;
        if self.name_taken(&name, parent, Some(id))? {
            return Err(self.taken_error(&name, parent));
        }
        self.conn.execute(
            "UPDATE shelves SET name = ?1 WHERE id = ?2",
            params![name, id],
        )?;
        self.shelf(id)
    }

    pub fn set_shelf_color(&self, id: i64, color: Option<&str>) -> Result<Shelf> {
        let color = clean_color(color)?;
        if self.conn.execute(
            "UPDATE shelves SET color = ?1 WHERE id = ?2",
            params![color, id],
        )? == 0
        {
            return Err(no_shelf());
        }
        self.shelf(id)
    }

    /// Ids of the shelves directly inside `parent`, in order.
    fn children(&self, parent: Option<i64>) -> Result<Vec<i64>> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT id FROM shelves WHERE parent_id IS ?1 ORDER BY position, id")?;
        let ids = stmt
            .query_map([parent], |r| r.get(0))?
            .collect::<std::result::Result<Vec<i64>, _>>()?;
        Ok(ids)
    }

    /// Delete a shelf. Its books stay in the library, and its sub-shelves
    /// (with their books) move up into its place.
    pub fn delete_shelf(&mut self, id: i64) -> Result<()> {
        let parent = self.parent_of(id)?;
        let siblings = self.children(parent)?;
        let kids = self.children(Some(id))?;
        let mut renames = Vec::new();
        for k in &kids {
            let name: String =
                self.conn
                    .query_row("SELECT name FROM shelves WHERE id = ?1", [k], |r| r.get(0))?;
            // Siblings it will join, other than the shelf being deleted.
            let clash: Option<i64> = self
                .conn
                .query_row(
                    "SELECT id FROM shelves WHERE lower(name) = lower(?1)
                     AND parent_id IS ?2 AND id != ?3",
                    params![name, parent, id],
                    |r| r.get(0),
                )
                .optional()?;
            if clash.is_some() {
                let mut n = 2;
                let fresh = loop {
                    let c = format!("{name} ({n})");
                    if !self.name_taken(&c, parent, Some(*k))?
                        && !renames
                            .iter()
                            .any(|(_, r): &(i64, String)| r.eq_ignore_ascii_case(&c))
                    {
                        break c;
                    }
                    n += 1;
                };
                renames.push((*k, fresh));
            }
        }
        let order: Vec<i64> = siblings
            .iter()
            .flat_map(|&s| if s == id { kids.clone() } else { vec![s] })
            .collect();
        let tx = self.conn.transaction()?;
        for (k, name) in &renames {
            tx.execute(
                "UPDATE shelves SET name = ?1 WHERE id = ?2",
                params![name, k],
            )?;
        }
        for (pos, s) in order.iter().enumerate() {
            tx.execute(
                "UPDATE shelves SET parent_id = ?1, position = ?2 WHERE id = ?3",
                params![parent, pos as i64, s],
            )?;
        }
        tx.execute("DELETE FROM shelves WHERE id = ?1", [id])?;
        tx.commit()?;
        Ok(())
    }

    /// Move a shelf (with its sub-shelves) into `parent` (None for the top
    /// level), just before the sibling `before`, or at the end.
    pub fn place_shelf(
        &mut self,
        id: i64,
        parent: Option<i64>,
        before: Option<i64>,
    ) -> Result<Vec<Shelf>> {
        let old_parent = self.parent_of(id)?;
        if let Some(p) = parent {
            self.parent_of(p)?;
            if self.shelf_and_descendants(id)?.contains(&p) {
                return Err(Error::Invalid(
                    "a shelf can't go inside itself or one of its own sub-shelves".into(),
                ));
            }
        }
        if parent != old_parent {
            let name: String =
                self.conn
                    .query_row("SELECT name FROM shelves WHERE id = ?1", [id], |r| r.get(0))?;
            if self.name_taken(&name, parent, Some(id))? {
                return Err(self.taken_error(&name, parent));
            }
        }
        let mut order: Vec<i64> = self
            .children(parent)?
            .into_iter()
            .filter(|&s| s != id)
            .collect();
        let at = before
            .and_then(|b| order.iter().position(|&s| s == b))
            .unwrap_or(order.len());
        order.insert(at, id);
        let tx = self.conn.transaction()?;
        tx.execute(
            "UPDATE shelves SET parent_id = ?1 WHERE id = ?2",
            params![parent, id],
        )?;
        for (pos, s) in order.iter().enumerate() {
            tx.execute(
                "UPDATE shelves SET position = ?1 WHERE id = ?2",
                params![pos as i64, s],
            )?;
        }
        tx.commit()?;
        self.shelves()
    }

    /// Put shelves in this order. Shelves not listed keep their relative
    /// order after the listed ones. Only order among siblings matters.
    pub fn reorder_shelves(&mut self, ids: &[i64]) -> Result<Vec<Shelf>> {
        let current: Vec<i64> = self.shelves()?.into_iter().map(|s| s.id).collect();
        let order: Vec<i64> = ids
            .iter()
            .copied()
            .filter(|id| current.contains(id))
            .chain(current.iter().copied().filter(|id| !ids.contains(id)))
            .collect();
        let tx = self.conn.transaction()?;
        for (pos, id) in order.iter().enumerate() {
            tx.execute(
                "UPDATE shelves SET position = ?1 WHERE id = ?2",
                params![pos as i64, id],
            )?;
        }
        tx.commit()?;
        self.shelves()
    }

    /// Put books in a series, numbered, or take them out of one. Series
    /// names are tidied the way shelf names are. Returns how many changed.
    pub fn set_series(&mut self, entries: &[SeriesAssign]) -> Result<usize> {
        let tx = self.conn.transaction()?;
        let mut n = 0;
        for e in entries {
            let series = e
                .series
                .as_deref()
                .map(|s| s.split_whitespace().collect::<Vec<_>>().join(" "))
                .filter(|s| !s.is_empty())
                .map(|s| s.chars().take(200).collect::<String>());
            let index = series
                .as_ref()
                .and(e.index)
                .filter(|i| i.is_finite() && *i >= 0.0);
            n += tx.execute(
                "UPDATE books SET series = ?1, series_index = ?2 WHERE id = ?3",
                params![series, index, e.id],
            )?;
        }
        tx.commit()?;
        Ok(n)
    }

    /// Put books on a shelf. Returns how many weren't on it already.
    pub fn add_to_shelf(&mut self, shelf_id: i64, book_ids: &[i64]) -> Result<usize> {
        self.shelf(shelf_id)?;
        let tx = self.conn.transaction()?;
        let mut added = 0;
        let at = now();
        for id in book_ids {
            added += tx.execute(
                "INSERT OR IGNORE INTO shelf_books (shelf_id, book_id, added_at)
                 SELECT ?1, id, ?3 FROM books WHERE id = ?2",
                params![shelf_id, id, at],
            )?;
        }
        tx.commit()?;
        Ok(added)
    }

    /// Take books off a shelf. Returns how many were on it.
    pub fn remove_from_shelf(&mut self, shelf_id: i64, book_ids: &[i64]) -> Result<usize> {
        let tx = self.conn.transaction()?;
        let mut removed = 0;
        for id in book_ids {
            removed += tx.execute(
                "DELETE FROM shelf_books WHERE shelf_id = ?1 AND book_id = ?2",
                params![shelf_id, id],
            )?;
        }
        tx.commit()?;
        Ok(removed)
    }

    /// Move books from one shelf to another in one step.
    pub fn move_to_shelf(&mut self, from: i64, to: i64, book_ids: &[i64]) -> Result<usize> {
        if from == to {
            return Ok(0);
        }
        self.shelf(to)?;
        let tx = self.conn.transaction()?;
        let at = now();
        let mut moved = 0;
        for id in book_ids {
            let was_on = tx.execute(
                "DELETE FROM shelf_books WHERE shelf_id = ?1 AND book_id = ?2",
                params![from, id],
            )?;
            if was_on > 0 {
                tx.execute(
                    "INSERT OR IGNORE INTO shelf_books (shelf_id, book_id, added_at)
                     VALUES (?1, ?2, ?3)",
                    params![to, id, at],
                )?;
                moved += 1;
            }
        }
        tx.commit()?;
        Ok(moved)
    }

    pub fn set_hidden(&mut self, book_ids: &[i64], hidden: bool) -> Result<usize> {
        let tx = self.conn.transaction()?;
        let mut n = 0;
        for id in book_ids {
            n += tx.execute(
                "UPDATE books SET hidden = ?1 WHERE id = ?2",
                params![hidden as i64, id],
            )?;
        }
        tx.commit()?;
        Ok(n)
    }

    /// Mark books finished (keeping the date of an earlier mark) or not.
    pub fn set_finished(&mut self, book_ids: &[i64], finished: bool) -> Result<usize> {
        let tx = self.conn.transaction()?;
        let at = now();
        let mut n = 0;
        for id in book_ids {
            n += if finished {
                tx.execute(
                    "UPDATE books SET finished_at = COALESCE(finished_at, ?1) WHERE id = ?2",
                    params![at, id],
                )?
            } else {
                tx.execute("UPDATE books SET finished_at = NULL WHERE id = ?1", [id])?
            };
        }
        tx.commit()?;
        Ok(n)
    }

    /// Add one tag to many books.
    pub fn add_tag(&mut self, book_ids: &[i64], tag: &str) -> Result<usize> {
        let tag = tag.trim();
        if tag.is_empty() {
            return Err(Error::Invalid("a tag can't be empty".into()));
        }
        let tx = self.conn.transaction()?;
        let mut n = 0;
        for id in book_ids {
            n += tx.execute(
                "INSERT OR IGNORE INTO book_tags (book_id, tag)
                 SELECT id, ?2 FROM books WHERE id = ?1",
                params![id, tag],
            )?;
        }
        tx.commit()?;
        Ok(n)
    }

    /// Remove one tag from many books.
    pub fn remove_tag(&mut self, book_ids: &[i64], tag: &str) -> Result<usize> {
        let tx = self.conn.transaction()?;
        let mut n = 0;
        for id in book_ids {
            n += tx.execute(
                "DELETE FROM book_tags WHERE book_id = ?1 AND tag = ?2",
                params![id, tag],
            )?;
        }
        tx.commit()?;
        Ok(n)
    }

    /// Delete several books and their files. Returns the ids that failed,
    /// with why, and carries on past them.
    pub fn delete_books(&self, book_ids: &[i64]) -> Vec<(i64, String)> {
        book_ids
            .iter()
            .filter_map(|&id| self.delete_book(id).err().map(|e| (id, e.to_string())))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::db::{BookQuery, Visibility};
    use crate::{BookMetadata, Format};

    fn lib_with_books(n: usize) -> (tempfile::TempDir, Library, Vec<i64>) {
        let tmp = tempfile::tempdir().unwrap();
        let mut lib = Library::open(tmp.path()).unwrap();
        let ids = (0..n)
            .map(|i| {
                let meta = BookMetadata {
                    title: Some(format!("Book {i}")),
                    ..Default::default()
                };
                lib.insert_book(
                    &meta,
                    Format::Epub,
                    Path::new(&format!("/x/{i}.epub")),
                    &format!("h{i}"),
                    1,
                )
                .unwrap()
                .id
            })
            .collect();
        (tmp, lib, ids)
    }

    fn titles(lib: &Library, q: BookQuery) -> Vec<String> {
        let mut v: Vec<String> = lib
            .list_books(&q)
            .unwrap()
            .into_iter()
            .map(|b| b.title)
            .collect();
        v.sort();
        v
    }

    #[test]
    fn shelves_crud_and_order() {
        let (_t, mut lib, _) = lib_with_books(0);
        let a = lib
            .create_shelf("  School   shelf ", Some("#23443B"), None)
            .unwrap();
        assert_eq!(a.name, "School shelf");
        assert_eq!(a.color.as_deref(), Some("#23443b"));
        let b = lib.create_shelf("Holiday", None, None).unwrap();
        assert!(lib.create_shelf("school SHELF", None, None).is_err());
        assert!(lib.create_shelf("   ", None, None).is_err());
        assert!(lib
            .create_shelf("x", Some("red; background:url(x)"), None)
            .is_err());
        assert_eq!(lib.rename_shelf(b.id, "Summer").unwrap().name, "Summer");
        // Renaming to its own name (other case) is fine.
        assert_eq!(lib.rename_shelf(b.id, "summer").unwrap().name, "summer");
        assert!(lib.rename_shelf(b.id, "School shelf").is_err());

        let order = lib.reorder_shelves(&[b.id]).unwrap();
        assert_eq!(order.iter().map(|s| s.id).collect::<Vec<_>>(), [b.id, a.id]);
        lib.delete_shelf(a.id).unwrap();
        assert_eq!(lib.shelves().unwrap().len(), 1);
        assert!(lib.delete_shelf(a.id).is_err());
    }

    #[test]
    fn books_on_shelves_move_hide_finish() {
        let (_t, mut lib, ids) = lib_with_books(4);
        let school = lib.create_shelf("School", None, None).unwrap().id;
        let fun = lib.create_shelf("Fun", None, None).unwrap().id;

        assert_eq!(lib.add_to_shelf(school, &ids[..3]).unwrap(), 3);
        // Already there, and a missing book, add nothing.
        assert_eq!(lib.add_to_shelf(school, &[ids[0], 999]).unwrap(), 0);
        assert!(lib.add_to_shelf(999, &ids).is_err());
        assert_eq!(lib.add_to_shelf(fun, &[ids[0]]).unwrap(), 1);
        assert_eq!(lib.get_book(ids[0]).unwrap().shelves, [school, fun]);

        let on = |lib: &Library, s| {
            titles(
                lib,
                BookQuery {
                    shelf: Some(s),
                    ..Default::default()
                },
            )
        };
        assert_eq!(on(&lib, school), ["Book 0", "Book 1", "Book 2"]);

        // Only books that were on the source shelf move.
        assert_eq!(
            lib.move_to_shelf(school, fun, &[ids[0], ids[1], ids[3]])
                .unwrap(),
            2
        );
        assert_eq!(on(&lib, school), ["Book 2"]);
        assert_eq!(on(&lib, fun), ["Book 0", "Book 1"]);
        assert_eq!(lib.remove_from_shelf(fun, &[ids[0]]).unwrap(), 1);
        assert_eq!(on(&lib, fun), ["Book 1"]);

        // Hidden books leave every view and count but "Hidden".
        lib.set_hidden(&[ids[1]], true).unwrap();
        assert!(on(&lib, fun).is_empty());
        assert_eq!(lib.shelf(fun).unwrap().count, 0);
        assert_eq!(
            titles(&lib, BookQuery::default()),
            ["Book 0", "Book 2", "Book 3"]
        );
        let hidden = BookQuery {
            visibility: Visibility::Hidden,
            ..Default::default()
        };
        assert_eq!(titles(&lib, hidden.clone()), ["Book 1"]);
        lib.set_hidden(&[ids[1]], false).unwrap();
        assert!(titles(&lib, hidden).is_empty());

        lib.set_finished(&[ids[2], ids[3]], true).unwrap();
        let first = lib.get_book(ids[2]).unwrap().finished_at.unwrap();
        lib.set_finished(&[ids[2]], true).unwrap();
        assert_eq!(lib.get_book(ids[2]).unwrap().finished_at.unwrap(), first);
        let done = BookQuery {
            finished: Some(true),
            ..Default::default()
        };
        assert_eq!(titles(&lib, done.clone()), ["Book 2", "Book 3"]);
        lib.set_finished(&[ids[3]], false).unwrap();
        assert_eq!(titles(&lib, done), ["Book 2"]);

        assert_eq!(lib.add_tag(&ids[..2], " class ").unwrap(), 2);
        assert_eq!(lib.get_book(ids[0]).unwrap().tags, ["class"]);
        assert_eq!(lib.remove_tag(&ids, "class").unwrap(), 2);

        // Deleting a shelf keeps its books; deleting books empties shelves.
        lib.delete_shelf(fun).unwrap();
        assert_eq!(lib.list_books(&BookQuery::default()).unwrap().len(), 4);
        let failed = lib.delete_books(&[ids[2], 999]);
        assert_eq!(failed.len(), 1);
        assert_eq!(failed[0].0, 999);
        assert_eq!(lib.shelf(school).unwrap().count, 0);
    }

    fn tree(lib: &Library) -> Vec<(String, i64, i64, i64)> {
        lib.shelves()
            .unwrap()
            .into_iter()
            .map(|s| (s.name, s.depth, s.count, s.total))
            .collect()
    }

    #[test]
    fn sub_shelves_nest_move_and_count() {
        let (_t, mut lib, ids) = lib_with_books(4);
        let fantasy = lib.create_shelf("Fantasy", None, None).unwrap().id;
        let school = lib.create_shelf("School", None, None).unwrap().id;
        let tolkien = lib.create_shelf("Tolkien", None, Some(fantasy)).unwrap();
        assert_eq!((tolkien.parent_id, tolkien.depth), (Some(fantasy), 1));
        let disc = lib
            .create_shelf("Discworld", None, Some(fantasy))
            .unwrap()
            .id;
        assert!(lib.create_shelf("x", None, Some(999)).is_err());

        // Same name is fine under another parent, not beside a sibling.
        let school_fantasy = lib.create_shelf("Fantasy", None, Some(school)).unwrap().id;
        assert!(lib.create_shelf("tolkien", None, Some(fantasy)).is_err());
        assert!(lib.rename_shelf(disc, "TOLKIEN").is_err());

        lib.add_to_shelf(fantasy, &[ids[0]]).unwrap();
        lib.add_to_shelf(tolkien.id, &[ids[0], ids[1]]).unwrap();
        lib.add_to_shelf(disc, &[ids[2]]).unwrap();
        // Depth-first, siblings in order; totals count each book once.
        assert_eq!(
            tree(&lib),
            [
                ("Fantasy".into(), 0, 1, 3),
                ("Tolkien".into(), 1, 2, 2),
                ("Discworld".into(), 1, 1, 1),
                ("School".into(), 0, 0, 0),
                ("Fantasy".into(), 1, 0, 0),
            ]
        );

        let deep = |lib: &Library, s, deep| {
            titles(
                lib,
                BookQuery {
                    shelf: Some(s),
                    shelf_deep: deep,
                    ..Default::default()
                },
            )
        };
        assert_eq!(deep(&lib, fantasy, false), ["Book 0"]);
        assert_eq!(deep(&lib, fantasy, true), ["Book 0", "Book 1", "Book 2"]);

        // No shelf inside itself or its own sub-shelf.
        assert!(lib.place_shelf(fantasy, Some(fantasy), None).is_err());
        assert!(lib.place_shelf(fantasy, Some(disc), None).is_err());
        // Not beside a sibling of the same name.
        assert!(lib.place_shelf(school_fantasy, None, None).is_err());

        // Reorder within a parent, then move under another.
        lib.place_shelf(disc, Some(fantasy), Some(tolkien.id))
            .unwrap();
        assert_eq!(tree(&lib)[1].0, "Discworld");
        lib.place_shelf(disc, Some(school), None).unwrap();
        lib.place_shelf(school, None, Some(fantasy)).unwrap();
        assert_eq!(
            tree(&lib)
                .iter()
                .map(|t| (t.0.as_str(), t.1))
                .collect::<Vec<_>>(),
            [
                ("School", 0),
                ("Fantasy", 1),
                ("Discworld", 1),
                ("Fantasy", 0),
                ("Tolkien", 1),
            ]
        );
        assert_eq!(lib.shelf(school).unwrap().total, 1);
        // Hidden books leave totals too.
        lib.set_hidden(&[ids[2]], true).unwrap();
        assert_eq!(lib.shelf(school).unwrap().total, 0);
        lib.set_hidden(&[ids[2]], false).unwrap();

        // Deleting School moves its sub-shelves up into its place; the one
        // whose name clashes with a new sibling gets a number.
        lib.delete_shelf(school).unwrap();
        assert_eq!(
            tree(&lib)
                .iter()
                .map(|t| (t.0.as_str(), t.1))
                .collect::<Vec<_>>(),
            [
                ("Fantasy (2)", 0),
                ("Discworld", 0),
                ("Fantasy", 0),
                ("Tolkien", 1),
            ]
        );
        assert_eq!(lib.list_books(&BookQuery::default()).unwrap().len(), 4);
        assert_eq!(lib.shelf(disc).unwrap().count, 1);
    }

    #[test]
    fn series_assign_rename_and_clear() {
        let (_t, mut lib, ids) = lib_with_books(3);
        let n = lib
            .set_series(&[
                SeriesAssign {
                    id: ids[0],
                    series: Some("  The   Expanse ".into()),
                    index: Some(1.0),
                },
                SeriesAssign {
                    id: ids[1],
                    series: Some("The Expanse".into()),
                    index: Some(2.5),
                },
                SeriesAssign {
                    id: ids[2],
                    series: Some("Other".into()),
                    index: Some(f64::NAN),
                },
                SeriesAssign {
                    id: 999,
                    series: Some("x".into()),
                    index: None,
                },
            ])
            .unwrap();
        assert_eq!(n, 3);
        let b = lib.get_book(ids[0]).unwrap();
        assert_eq!(
            (b.series.as_deref(), b.series_index),
            (Some("The Expanse"), Some(1.0))
        );
        assert_eq!(lib.get_book(ids[2]).unwrap().series_index, None);

        let in_series = |lib: &Library, s: &str| {
            titles(
                lib,
                BookQuery {
                    series: Some(s.into()),
                    ..Default::default()
                },
            )
        };
        assert_eq!(in_series(&lib, "the expanse"), ["Book 0", "Book 1"]);

        // Taking a book out of its series drops its number too.
        lib.set_series(&[SeriesAssign {
            id: ids[1],
            series: None,
            index: Some(3.0),
        }])
        .unwrap();
        let b = lib.get_book(ids[1]).unwrap();
        assert_eq!((b.series, b.series_index), (None, None));
        assert_eq!(in_series(&lib, "The Expanse"), ["Book 0"]);
    }
}
