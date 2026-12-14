//! User shelves and the bulk actions the library's multi-select uses.
//!
//! A shelf is a collection, not a folder: a book can be on any number of
//! shelves, and removing it from one leaves the book (and its other shelves)
//! alone. "Move" is remove-from-one plus add-to-another.

use rusqlite::{params, OptionalExtension};

use crate::db::now;
use crate::error::{Error, Result};
use crate::model::Shelf;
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

    /// All shelves in the user's order, with how many visible books each holds.
    pub fn shelves(&self) -> Result<Vec<Shelf>> {
        let mut stmt = self.conn.prepare(
            "SELECT s.id, s.name, s.color, s.position,
                (SELECT COUNT(*) FROM shelf_books sb JOIN books b ON b.id = sb.book_id
                 WHERE sb.shelf_id = s.id AND b.hidden = 0)
             FROM shelves s ORDER BY s.position, s.id",
        )?;
        let v = stmt
            .query_map([], |r| {
                Ok(Shelf {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    color: r.get(2)?,
                    position: r.get(3)?,
                    count: r.get(4)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(v)
    }

    pub fn shelf(&self, id: i64) -> Result<Shelf> {
        self.shelves()?
            .into_iter()
            .find(|s| s.id == id)
            .ok_or_else(no_shelf)
    }

    fn name_taken(&self, name: &str, except: Option<i64>) -> Result<bool> {
        let id: Option<i64> = self
            .conn
            .query_row(
                "SELECT id FROM shelves WHERE lower(name) = lower(?1) AND id IS NOT ?2",
                params![name, except],
                |r| r.get(0),
            )
            .optional()?;
        Ok(id.is_some())
    }

    /// Add a shelf at the end of the list. Names are unique, ignoring case.
    pub fn create_shelf(&self, name: &str, color: Option<&str>) -> Result<Shelf> {
        let name = clean_name(name)?;
        let color = clean_color(color)?;
        if self.name_taken(&name, None)? {
            return Err(Error::Invalid(format!(
                "there is already a shelf called {name}"
            )));
        }
        self.conn.execute(
            "INSERT INTO shelves (name, color, position, created_at)
             VALUES (?1, ?2, (SELECT COALESCE(MAX(position), -1) + 1 FROM shelves), ?3)",
            params![name, color, now()],
        )?;
        self.shelf(self.conn.last_insert_rowid())
    }

    pub fn rename_shelf(&self, id: i64, name: &str) -> Result<Shelf> {
        let name = clean_name(name)?;
        if self.name_taken(&name, Some(id))? {
            return Err(Error::Invalid(format!(
                "there is already a shelf called {name}"
            )));
        }
        if self.conn.execute(
            "UPDATE shelves SET name = ?1 WHERE id = ?2",
            params![name, id],
        )? == 0
        {
            return Err(no_shelf());
        }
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

    /// Delete a shelf. Its books stay in the library.
    pub fn delete_shelf(&self, id: i64) -> Result<()> {
        if self
            .conn
            .execute("DELETE FROM shelves WHERE id = ?1", [id])?
            == 0
        {
            return Err(no_shelf());
        }
        Ok(())
    }

    /// Put shelves in this order. Shelves not listed keep their relative
    /// order after the listed ones.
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
            .create_shelf("  School   shelf ", Some("#23443B"))
            .unwrap();
        assert_eq!(a.name, "School shelf");
        assert_eq!(a.color.as_deref(), Some("#23443b"));
        let b = lib.create_shelf("Holiday", None).unwrap();
        assert!(lib.create_shelf("school SHELF", None).is_err());
        assert!(lib.create_shelf("   ", None).is_err());
        assert!(lib
            .create_shelf("x", Some("red; background:url(x)"))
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
        let school = lib.create_shelf("School", None).unwrap().id;
        let fun = lib.create_shelf("Fun", None).unwrap().id;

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
}
