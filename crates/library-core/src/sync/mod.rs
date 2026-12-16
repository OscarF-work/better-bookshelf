//! Cross-device sync through storage the reader owns (a WebDAV server, a
//! cloud drive, or a folder another program keeps in sync).
//!
//! # How it works
//!
//! Every synced value has a key (`b/<file hash>/title`, `s/<shelf uid>/name`,
//! `m/<shelf uid>/<file hash>`, `a/<annotation uid>`) and a *stamp*: when it
//! last changed and on which device. The merged view of all keys lives in the
//! `sync_state` table.
//!
//! A sync run:
//!
//! 1. downloads the other devices' files from the remote `devices/` folder
//!    (skipping ones that haven't changed since last time),
//! 2. compares the library with `sync_state` to find local changes, and
//!    stamps them,
//! 3. merges the downloaded entries (the newest stamp wins, per key),
//! 4. writes the winners into the library,
//! 5. uploads this device's file: its whole merged view.
//!
//! Each device only ever writes its own file, so two devices never edit the
//! same remote file and cloud drives never make "conflicted copies". Merging
//! is idempotent and order-independent, so a missed or repeated run is
//! harmless.
//!
//! Removing a book from one device's library does not remove it from the
//! others: its synced values are kept, and come back if the same file is
//! imported again.

pub mod files;
pub mod gdrive;
pub mod transport;
pub mod webdav;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{Read, Write};
use std::sync::Mutex;

use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::db::{author_sort_key, now as now_rfc3339, sort_key, Library};
use crate::error::{Error, Result};

pub use files::{sync_files, FilesReport};
pub use gdrive::GDriveTransport;
pub use transport::{FolderTransport, RemoteFile, Transport};
pub use webdav::WebDavTransport;

/// Version of the remote file layout. A device that finds a newer one
/// refuses to merge instead of guessing.
pub const FORMAT: u32 = 1;
/// Folder (under the sync root) that holds one file per device.
pub const DEVICES_DIR: &str = "devices";
const FILE_SUFFIX: &str = ".json.gz";
/// A device file can't reasonably be bigger than this.
const MAX_DEVICE_FILE: usize = 64 * 1024 * 1024;

/// One synced value as it travels between devices.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Entry {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    v: Option<Value>,
    /// Deleted (a tombstone): remembered so the item doesn't come back.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    d: bool,
    t: String,
}

/// The file each device uploads.
#[derive(Debug, Serialize, Deserialize)]
struct DeviceFile {
    format: u32,
    device: String,
    name: String,
    entries: BTreeMap<String, Entry>,
}

/// A row of `sync_state`.
#[derive(Debug, Clone, PartialEq)]
struct State {
    value: Option<Value>,
    deleted: bool,
    stamp: String,
    /// False while a value from another device waits to be written into the
    /// library (usually because its book isn't on this device).
    applied: bool,
}

/// Another device that syncs with this one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Device {
    pub id: String,
    pub name: String,
}

/// A book whose reading position was moved by another device.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProgressMove {
    pub book_id: i64,
    pub title: String,
    pub from: Option<f64>,
    /// Where this device was, so the reader can go back.
    pub from_location: Option<String>,
    pub to: Option<f64>,
    pub to_location: Option<String>,
    pub device: String,
}

/// What a sync run did.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SyncReport {
    /// Changes from other devices written into this library.
    pub received: usize,
    /// Local changes found since the last run.
    pub sent: usize,
    pub uploaded: bool,
    pub devices: Vec<Device>,
    pub progress_moves: Vec<ProgressMove>,
    /// RFC 3339 time the run finished.
    pub finished_at: String,
}

// ---------- stamps ----------

/// A stamp is `<ms since 1970, 15 digits>.<counter, 5 digits>.<device id>`,
/// so plain string comparison orders them by time, then counter, then device.
fn stamp(ms: i64, ctr: u32, device: &str) -> String {
    format!("{:015}.{:05}.{}", ms.max(0), ctr, device)
}

fn stamp_ms(s: &str) -> i64 {
    s.split('.')
        .next()
        .and_then(|m| m.parse().ok())
        .unwrap_or(0)
}

fn stamp_device(s: &str) -> &str {
    s.splitn(3, '.').nth(2).unwrap_or("")
}

fn rfc3339_ms(s: &str) -> Option<i64> {
    time::OffsetDateTime::parse(s, &time::format_description::well_known::Rfc3339)
        .ok()
        .map(|t| (t.unix_timestamp_nanos() / 1_000_000) as i64)
}

fn ms_to_rfc3339(ms: i64) -> String {
    time::OffsetDateTime::from_unix_timestamp_nanos(ms as i128 * 1_000_000)
        .ok()
        .and_then(|t| {
            t.format(&time::format_description::well_known::Rfc3339)
                .ok()
        })
        .unwrap_or_default()
}

fn wall_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// A hybrid logical clock: wall time, but never going backwards and never
/// behind a stamp already seen from another device.
struct Clock {
    device: String,
    ms: i64,
    ctr: u32,
}

impl Clock {
    fn tick(&mut self) -> String {
        let w = wall_ms();
        if w > self.ms {
            self.ms = w;
            self.ctr = 0;
        } else {
            self.ctr += 1;
        }
        stamp(self.ms, self.ctr, &self.device)
    }

    fn observe(&mut self, s: &str) {
        let ms = stamp_ms(s);
        if ms > self.ms {
            self.ms = ms;
            self.ctr = 0;
        }
    }
}

/// How a value found in the library for the first time is stamped.
#[derive(Debug, Clone, Copy)]
enum Natural {
    /// Data from before sync was turned on: loses to any change made since.
    /// `1` for values someone chose (a tag, "hidden") so they beat untouched
    /// defaults from another device.
    Baseline(u32),
    /// The row records when it changed (reading position, annotations).
    At(i64),
}

struct Local {
    value: Value,
    natural: Natural,
}

// ---------- device identity ----------

impl Library {
    fn meta_get(&self, key: &str) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row("SELECT value FROM sync_meta WHERE key = ?1", [key], |r| {
                r.get(0)
            })
            .optional()?)
    }

    fn meta_set(&self, key: &str, value: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO sync_meta (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    /// This device's sync id, made on first use.
    pub fn sync_device_id(&self) -> Result<String> {
        if let Some(id) = self.meta_get("device_id")? {
            return Ok(id);
        }
        let id: String = self
            .conn
            .query_row("SELECT lower(hex(randomblob(8)))", [], |r| r.get(0))?;
        self.meta_set("device_id", &id)?;
        Ok(id)
    }

    /// The name other devices show for this one.
    pub fn sync_device_name(&self) -> Result<String> {
        Ok(self
            .meta_get("device_name")?
            .unwrap_or_else(|| "This device".to_string()))
    }

    pub fn set_sync_device_name(&self, name: &str) -> Result<()> {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 60 {
            return Err(Error::Invalid(
                "a device name needs 1 to 60 characters".into(),
            ));
        }
        self.meta_set("device_name", name)
    }

    /// Devices seen in earlier runs (not this one).
    pub fn sync_devices(&self) -> Result<Vec<Device>> {
        let own = self.sync_device_id()?;
        let mut stmt = self
            .conn
            .prepare("SELECT key, value FROM sync_meta WHERE key LIKE 'device:%' ORDER BY value")?;
        let v = stmt
            .query_map([], |r| {
                let k: String = r.get(0)?;
                Ok(Device {
                    id: k.trim_start_matches("device:").to_string(),
                    name: r.get(1)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(v.into_iter().filter(|d| d.id != own).collect())
    }

    /// Forget everything sync knows, so the next run starts over (used when
    /// the reader connects a different account). The library itself is kept.
    pub fn reset_sync(&self) -> Result<()> {
        self.conn.execute_batch(
            "DELETE FROM sync_state;
             DELETE FROM sync_meta WHERE key NOT IN ('device_id', 'device_name');",
        )?;
        Ok(())
    }

    fn load_clock(&self, device: &str) -> Result<Clock> {
        let ms = self
            .meta_get("clock")?
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        Ok(Clock {
            device: device.to_string(),
            ms,
            ctr: 0,
        })
    }

    fn load_state(&self) -> Result<HashMap<String, State>> {
        let mut stmt = self
            .conn
            .prepare("SELECT key, value, deleted, stamp, applied FROM sync_state")?;
        let rows = stmt.query_map([], |r| {
            let v: Option<String> = r.get(1)?;
            Ok((
                r.get::<_, String>(0)?,
                State {
                    value: v.and_then(|v| serde_json::from_str(&v).ok()),
                    deleted: r.get::<_, i64>(2)? != 0,
                    stamp: r.get(3)?,
                    applied: r.get::<_, i64>(4)? != 0,
                },
            ))
        })?;
        let mut m = HashMap::new();
        for row in rows {
            let (k, s) = row?;
            m.insert(k, s);
        }
        Ok(m)
    }

    // ---------- reading the library ----------

    /// Every synced value as it stands in the library now.
    fn snapshot(&self) -> Result<BTreeMap<String, Local>> {
        let mut out = BTreeMap::new();
        let mut put = |k: String, value: Value, natural: Natural| {
            out.insert(k, Local { value, natural });
        };

        let mut tags: HashMap<i64, Vec<String>> = HashMap::new();
        {
            let mut stmt = self
                .conn
                .prepare("SELECT book_id, tag FROM book_tags ORDER BY tag")?;
            for row in stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))? {
                let (b, t) = row?;
                tags.entry(b).or_default().push(t);
            }
        }

        let mut stmt = self.conn.prepare(
            "SELECT id, file_hash, title, authors, language, publisher, description, series,
                    series_index, hidden, finished_at, progress_loc, progress_frac, last_opened_at
             FROM books",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, Option<String>>(4)?,
                r.get::<_, Option<String>>(5)?,
                r.get::<_, Option<String>>(6)?,
                r.get::<_, Option<String>>(7)?,
                r.get::<_, Option<f64>>(8)?,
                r.get::<_, i64>(9)? != 0,
                r.get::<_, Option<String>>(10)?,
                r.get::<_, Option<String>>(11)?,
                r.get::<_, Option<f64>>(12)?,
                r.get::<_, Option<String>>(13)?,
            ))
        })?;
        for row in rows {
            let (
                id,
                h,
                title,
                authors,
                lang,
                publ,
                desc,
                series,
                sidx,
                hidden,
                fin,
                loc,
                frac,
                opened,
            ) = row?;
            let base = Natural::Baseline(0);
            let authors: Vec<String> = authors
                .split('\u{1f}')
                .filter(|s| !s.is_empty())
                .map(String::from)
                .collect();
            put(format!("b/{h}/title"), json!(title), base);
            put(format!("b/{h}/authors"), json!(authors), base);
            put(format!("b/{h}/language"), json!(lang), base);
            put(format!("b/{h}/publisher"), json!(publ), base);
            put(format!("b/{h}/description"), json!(desc), base);
            put(
                format!("b/{h}/series"),
                match series {
                    Some(s) => json!({ "name": s, "index": sidx }),
                    None => Value::Null,
                },
                base,
            );
            let t = tags.remove(&id).unwrap_or_default();
            let tn = Natural::Baseline(if t.is_empty() { 0 } else { 1 });
            put(format!("b/{h}/tags"), json!(t), tn);
            put(
                format!("b/{h}/hidden"),
                json!(hidden),
                Natural::Baseline(hidden as u32),
            );
            let fnat = fin
                .as_deref()
                .and_then(rfc3339_ms)
                .map(Natural::At)
                .unwrap_or(base);
            put(format!("b/{h}/finished"), json!(fin), fnat);
            let pnat = opened
                .as_deref()
                .and_then(rfc3339_ms)
                .map(Natural::At)
                .unwrap_or(base);
            let progress = match (&loc, &opened) {
                (None, None) => Value::Null,
                _ => json!({ "loc": loc, "frac": frac, "at": opened }),
            };
            put(format!("b/{h}/progress"), progress, pnat);
        }
        drop(stmt);

        // Shelves.
        let mut stmt = self.conn.prepare(
            "SELECT s.uid, s.name, s.color, s.position, p.uid
             FROM shelves s LEFT JOIN shelves p ON p.id = s.parent_id",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, Option<String>>(4)?,
            ))
        })?;
        for row in rows {
            let (u, name, color, pos, parent) = row?;
            let base = Natural::Baseline(0);
            put(format!("s/{u}/name"), json!(name), base);
            put(format!("s/{u}/color"), json!(color), base);
            put(
                format!("s/{u}/place"),
                json!({ "parent": parent, "position": pos }),
                base,
            );
        }
        drop(stmt);

        let mut stmt = self.conn.prepare(
            "SELECT s.uid, b.file_hash FROM shelf_books sb
             JOIN shelves s ON s.id = sb.shelf_id JOIN books b ON b.id = sb.book_id",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        for row in rows {
            let (u, h) = row?;
            put(format!("m/{u}/{h}"), json!(true), Natural::Baseline(0));
        }
        drop(stmt);

        let mut stmt = self.conn.prepare(
            "SELECT a.uid, b.file_hash, a.kind, a.location, a.color, a.style, a.text, a.note,
                    a.chapter, a.fraction, a.created_at, a.updated_at
             FROM annotations a JOIN books b ON b.id = a.book_id",
        )?;
        let rows = stmt.query_map([], |r| {
            let updated: String = r.get(11)?;
            Ok((
                r.get::<_, String>(0)?,
                json!({
                    "book": r.get::<_, String>(1)?,
                    "kind": r.get::<_, String>(2)?,
                    "location": r.get::<_, String>(3)?,
                    "color": r.get::<_, Option<String>>(4)?,
                    "style": r.get::<_, Option<String>>(5)?,
                    "text": r.get::<_, String>(6)?,
                    "note": r.get::<_, String>(7)?,
                    "chapter": r.get::<_, String>(8)?,
                    "fraction": r.get::<_, Option<f64>>(9)?,
                    "created_at": r.get::<_, String>(10)?,
                    "updated_at": updated,
                }),
                updated,
            ))
        })?;
        for row in rows {
            let (u, v, updated) = row?;
            let nat = rfc3339_ms(&updated)
                .map(Natural::At)
                .unwrap_or(Natural::Baseline(0));
            put(format!("a/{u}"), v, nat);
        }
        Ok(out)
    }

    fn book_ids_by_hash(&self) -> Result<HashMap<String, i64>> {
        let mut stmt = self.conn.prepare("SELECT file_hash, id FROM books")?;
        let m = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?
            .collect::<std::result::Result<HashMap<_, _>, _>>()?;
        Ok(m)
    }
}

/// The book a key depends on, if any.
fn key_book<'a>(key: &'a str, value: Option<&'a Value>) -> Option<&'a str> {
    let mut parts = key.split('/');
    match parts.next()? {
        "b" => parts.next(),
        "m" => {
            parts.next();
            parts.next()
        }
        "a" => value?.get("book")?.as_str(),
        _ => None,
    }
}

/// Compare local values with the merged state and stamp what changed.
/// Returns how many keys changed.
fn diff_local(
    state: &mut HashMap<String, State>,
    snap: &BTreeMap<String, Local>,
    books: &HashSet<String>,
    clock: &mut Clock,
    removed: &mut HashSet<String>,
) -> usize {
    let mut changed = 0;
    for (key, local) in snap {
        match state.get_mut(key) {
            None => {
                let t = match local.natural {
                    Natural::Baseline(n) => stamp(0, n, &clock.device),
                    Natural::At(ms) => stamp(ms, 0, &clock.device),
                };
                state.insert(
                    key.clone(),
                    State {
                        value: Some(local.value.clone()),
                        deleted: false,
                        stamp: t,
                        applied: true,
                    },
                );
                changed += 1;
            }
            // A value from another device that is about to be written in.
            Some(st) if !st.applied => {}
            Some(st) => {
                if st.deleted || st.value.as_ref() != Some(&local.value) {
                    let at = match local.natural {
                        Natural::At(ms) => Some(stamp(ms, 0, &clock.device)),
                        Natural::Baseline(_) => None,
                    };
                    st.stamp = match at {
                        Some(a) if a > st.stamp => a,
                        _ => clock.tick(),
                    };
                    st.value = Some(local.value.clone());
                    st.deleted = false;
                    changed += 1;
                }
            }
        }
    }
    // Gone from the library: deleted here, unless its whole book is gone
    // (then it's kept for when the book comes back).
    for (key, st) in state.iter_mut() {
        if !st.applied || st.deleted || snap.contains_key(key) {
            continue;
        }
        match key_book(key, st.value.as_ref()) {
            Some(h) if !books.contains(h) => {
                if key.starts_with("b/") {
                    removed.insert(h.to_string());
                }
                st.applied = false
            }
            _ => {
                st.deleted = true;
                st.stamp = clock.tick();
                changed += 1;
            }
        }
    }
    changed
}

/// What applying one key did.
enum Applied {
    Done,
    /// Its book or shelf isn't here yet; try again on a later run.
    Waiting,
}

struct Apply<'a> {
    tx: &'a rusqlite::Transaction<'a>,
    books: &'a HashMap<String, i64>,
}

impl Apply<'_> {
    fn shelf_id(&self, uid: &str) -> Result<Option<i64>> {
        Ok(self
            .tx
            .query_row("SELECT id FROM shelves WHERE uid = ?1", [uid], |r| r.get(0))
            .optional()?)
    }

    fn shelf_name(&self, uid: &str, st: &State, adopt: bool) -> Result<Applied> {
        let id = self.shelf_id(uid)?;
        if st.deleted {
            if let Some(id) = id {
                // Sub-shelves move up into its place, as when deleting by hand.
                let parent: Option<i64> = self.tx.query_row(
                    "SELECT parent_id FROM shelves WHERE id = ?1",
                    [id],
                    |r| r.get(0),
                )?;
                self.tx.execute(
                    "UPDATE shelves SET parent_id = ?1 WHERE parent_id = ?2",
                    params![parent, id],
                )?;
                self.tx.execute("DELETE FROM shelves WHERE id = ?1", [id])?;
            }
            return Ok(Applied::Done);
        }
        let Some(name) = st.value.as_ref().and_then(Value::as_str) else {
            return Ok(Applied::Done);
        };
        match id {
            Some(id) => {
                self.tx.execute(
                    "UPDATE shelves SET name = ?1 WHERE id = ?2",
                    params![name, id],
                )?;
            }
            None => {
                // On the first run, a shelf both devices already had (same
                // name, at the top level) becomes one shelf, not two.
                let same: Option<i64> = if adopt {
                    self.tx
                        .query_row(
                            "SELECT id FROM shelves WHERE lower(name) = lower(?1)
                             AND parent_id IS NULL ORDER BY id LIMIT 1",
                            [name],
                            |r| r.get(0),
                        )
                        .optional()?
                } else {
                    None
                };
                match same {
                    Some(id) => {
                        self.tx.execute(
                            "UPDATE shelves SET uid = ?1 WHERE id = ?2",
                            params![uid, id],
                        )?;
                    }
                    None => {
                        self.tx.execute(
                            "INSERT INTO shelves (name, color, position, created_at, parent_id, uid)
                             VALUES (?1, NULL, (SELECT COALESCE(MAX(position), -1) + 1 FROM shelves
                                     WHERE parent_id IS NULL), ?2, NULL, ?3)",
                            params![name, now_rfc3339(), uid],
                        )?;
                    }
                }
            }
        }
        Ok(Applied::Done)
    }

    fn shelf_field(&self, uid: &str, field: &str, st: &State) -> Result<Applied> {
        let Some(id) = self.shelf_id(uid)? else {
            return Ok(if st.deleted {
                Applied::Done
            } else {
                Applied::Waiting
            });
        };
        if st.deleted {
            return Ok(Applied::Done);
        }
        let v = st.value.clone().unwrap_or(Value::Null);
        match field {
            "color" => {
                self.tx.execute(
                    "UPDATE shelves SET color = ?1 WHERE id = ?2",
                    params![v.as_str(), id],
                )?;
            }
            "place" => {
                let pos = v.get("position").and_then(Value::as_i64).unwrap_or(0);
                let mut parent = match v.get("parent").and_then(Value::as_str) {
                    Some(p) => self.shelf_id(p)?,
                    None => None,
                };
                // Two devices moving shelves into each other can't make a loop.
                if let Some(p) = parent {
                    let inside: bool = self.tx.query_row(
                        "WITH RECURSIVE sub(id) AS (SELECT ?1
                            UNION SELECT c.id FROM shelves c JOIN sub ON c.parent_id = sub.id)
                         SELECT EXISTS (SELECT 1 FROM sub WHERE id = ?2)",
                        params![id, p],
                        |r| r.get(0),
                    )?;
                    if inside {
                        parent = None;
                    }
                }
                self.tx.execute(
                    "UPDATE shelves SET parent_id = ?1, position = ?2 WHERE id = ?3",
                    params![parent, pos, id],
                )?;
            }
            _ => {}
        }
        Ok(Applied::Done)
    }

    fn book_field(&self, hash: &str, field: &str, st: &State) -> Result<(Applied, Option<i64>)> {
        let Some(&id) = self.books.get(hash) else {
            return Ok((Applied::Waiting, None));
        };
        if st.deleted {
            return Ok((Applied::Done, None));
        }
        let v = st.value.clone().unwrap_or(Value::Null);
        let tx = self.tx;
        match field {
            "title" => {
                if let Some(t) = v.as_str().filter(|t| !t.trim().is_empty()) {
                    tx.execute(
                        "UPDATE books SET title = ?1, sort_title = ?2 WHERE id = ?3",
                        params![t, sort_key(t), id],
                    )?;
                }
            }
            "authors" => {
                let a: Vec<String> = serde_json::from_value(v).unwrap_or_default();
                tx.execute(
                    "UPDATE books SET authors = ?1, sort_author = ?2 WHERE id = ?3",
                    params![
                        a.join("\u{1f}"),
                        a.first().map(|x| author_sort_key(x)).unwrap_or_default(),
                        id
                    ],
                )?;
            }
            "language" | "publisher" | "description" => {
                tx.execute(
                    &format!("UPDATE books SET {field} = ?1 WHERE id = ?2"),
                    params![v.as_str(), id],
                )?;
            }
            "series" => {
                let name = v.get("name").and_then(Value::as_str);
                let index = v.get("index").and_then(Value::as_f64);
                tx.execute(
                    "UPDATE books SET series = ?1, series_index = ?2 WHERE id = ?3",
                    params![name, index, id],
                )?;
            }
            "tags" => {
                let tags: Vec<String> = serde_json::from_value(v).unwrap_or_default();
                tx.execute("DELETE FROM book_tags WHERE book_id = ?1", [id])?;
                for t in tags {
                    tx.execute(
                        "INSERT OR IGNORE INTO book_tags (book_id, tag) VALUES (?1, ?2)",
                        params![id, t],
                    )?;
                }
            }
            "hidden" => {
                tx.execute(
                    "UPDATE books SET hidden = ?1 WHERE id = ?2",
                    params![v.as_bool().unwrap_or(false) as i64, id],
                )?;
            }
            "finished" => {
                tx.execute(
                    "UPDATE books SET finished_at = ?1 WHERE id = ?2",
                    params![v.as_str(), id],
                )?;
            }
            "progress" => {
                let loc = v.get("loc").and_then(Value::as_str);
                let frac = v
                    .get("frac")
                    .and_then(Value::as_f64)
                    .map(|f| f.clamp(0.0, 1.0));
                let at = v.get("at").and_then(Value::as_str);
                tx.execute(
                    "UPDATE books SET progress_loc = ?1, progress_frac = ?2, last_opened_at = ?3
                     WHERE id = ?4",
                    params![loc, frac, at, id],
                )?;
            }
            _ => {}
        }
        Ok((Applied::Done, Some(id)))
    }

    fn membership(&self, uid: &str, hash: &str, st: &State) -> Result<Applied> {
        let (Some(&book), Some(shelf)) = (self.books.get(hash), self.shelf_id(uid)?) else {
            return Ok(if st.deleted {
                Applied::Done
            } else {
                Applied::Waiting
            });
        };
        if st.deleted {
            self.tx.execute(
                "DELETE FROM shelf_books WHERE shelf_id = ?1 AND book_id = ?2",
                params![shelf, book],
            )?;
        } else {
            self.tx.execute(
                "INSERT OR IGNORE INTO shelf_books (shelf_id, book_id, added_at) VALUES (?1, ?2, ?3)",
                params![shelf, book, now_rfc3339()],
            )?;
        }
        Ok(Applied::Done)
    }

    fn annotation(&self, uid: &str, st: &State) -> Result<Applied> {
        if st.deleted {
            self.tx
                .execute("DELETE FROM annotations WHERE uid = ?1", [uid])?;
            return Ok(Applied::Done);
        }
        let Some(v) = st.value.as_ref() else {
            return Ok(Applied::Done);
        };
        let Some(&book) = v
            .get("book")
            .and_then(Value::as_str)
            .and_then(|h| self.books.get(h))
        else {
            return Ok(Applied::Waiting);
        };
        let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        let o = |k: &str| v.get(k).and_then(Value::as_str).map(String::from);
        let kind = s("kind");
        if !matches!(kind.as_str(), "highlight" | "bookmark") || s("location").is_empty() {
            tracing::warn!("sync: skipping malformed annotation {uid}");
            return Ok(Applied::Done);
        }
        let fraction = v.get("fraction").and_then(Value::as_f64);
        let now = now_rfc3339();
        let created = o("created_at").unwrap_or_else(|| now.clone());
        let updated = o("updated_at").unwrap_or(now);
        let n = self.tx.execute(
            "UPDATE annotations SET book_id = ?1, kind = ?2, location = ?3, color = ?4, style = ?5,
             text = ?6, note = ?7, chapter = ?8, fraction = ?9, created_at = ?10, updated_at = ?11
             WHERE uid = ?12",
            params![
                book,
                kind,
                s("location"),
                o("color"),
                o("style"),
                s("text"),
                s("note"),
                s("chapter"),
                fraction,
                created,
                updated,
                uid
            ],
        )?;
        if n == 0 {
            self.tx.execute(
                "INSERT INTO annotations (book_id, kind, location, color, style, text, note,
                 chapter, fraction, created_at, updated_at, uid)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                params![
                    book,
                    kind,
                    s("location"),
                    o("color"),
                    o("style"),
                    s("text"),
                    s("note"),
                    s("chapter"),
                    fraction,
                    created,
                    updated,
                    uid
                ],
            )?;
        }
        Ok(Applied::Done)
    }
}

/// Order in which keys are written: shelves before what sits on them.
fn apply_rank(key: &str) -> u8 {
    if key.starts_with("s/") && key.ends_with("/name") {
        0
    } else if key.starts_with("s/") {
        1
    } else if key.starts_with("b/") {
        2
    } else if key.starts_with("m/") {
        3
    } else {
        4
    }
}

fn gzip(data: &[u8]) -> Result<Vec<u8>> {
    let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    e.write_all(data)?;
    Ok(e.finish()?)
}

fn gunzip(data: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    flate2::read::GzDecoder::new(data)
        .take(MAX_DEVICE_FILE as u64 + 1)
        .read_to_end(&mut out)?;
    if out.len() > MAX_DEVICE_FILE {
        return Err(Error::Invalid(
            "a device file in the sync folder is too large".into(),
        ));
    }
    Ok(out)
}

/// This device's file and the path to upload it to.
pub type Upload = (String, Vec<u8>);

/// A device file fetched from the remote, waiting to be merged.
pub struct Fetched {
    name: String,
    etag: Option<String>,
    file: DeviceFile,
}

/// Download the other devices' files that changed since the last run.
/// Needs no access to the library beyond reading a few settings, so it can
/// run without holding the library lock for long.
pub fn fetch(lib: &Mutex<Library>, transport: &dyn Transport) -> Result<(Vec<Fetched>, bool)> {
    let (own, known): (String, HashMap<String, String>) = {
        let lib = lib
            .lock()
            .map_err(|_| Error::Invalid("library is busy".into()))?;
        let own = lib.sync_device_id()?;
        let mut stmt = lib
            .conn
            .prepare("SELECT key, value FROM sync_meta WHERE key LIKE 'etag:%'")?;
        let known = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
            .collect::<std::result::Result<HashMap<_, _>, _>>()?;
        (own, known)
    };
    let own_name = format!("{own}{FILE_SUFFIX}");
    let mut own_present = false;
    let mut out = Vec::new();
    for f in transport.list(DEVICES_DIR)? {
        if !f.name.ends_with(FILE_SUFFIX) {
            continue;
        }
        if f.name == own_name {
            own_present = true;
            continue;
        }
        if let (Some(e), Some(k)) = (&f.etag, known.get(&format!("etag:{}", f.name))) {
            if e == k {
                continue;
            }
        }
        let raw = transport.get(&format!("{DEVICES_DIR}/{}", f.name))?;
        let file: DeviceFile = match gunzip(&raw)
            .and_then(|j| serde_json::from_slice(&j).map_err(|e| Error::Invalid(e.to_string())))
        {
            Ok(f) => f,
            Err(e) => {
                // A half-uploaded or foreign file: skip it, try again next run.
                tracing::warn!("sync: skipping {}: {e}", f.name);
                continue;
            }
        };
        if file.format > FORMAT {
            return Err(Error::Invalid(
                "another device uses a newer version of sync. Update Better Bookshelf on this device to keep syncing."
                    .into(),
            ));
        }
        out.push(Fetched {
            name: f.name,
            etag: f.etag,
            file,
        });
    }
    Ok((out, own_present))
}

/// Find local changes, merge the fetched files and write the result into the
/// library. Returns the report and, if it changed, this device's file to
/// upload (with the path to put it at).
pub fn merge(
    lib: &mut Library,
    fetched: Vec<Fetched>,
    force_upload: bool,
) -> Result<(SyncReport, Option<Upload>)> {
    let own = lib.sync_device_id()?;
    let own_name = lib.sync_device_name()?;
    let first_run = lib.meta_get("synced_once")?.is_none();
    let mut clock = lib.load_clock(&own)?;
    let mut state = lib.load_state()?;
    let before = state.clone();
    let mut report = SyncReport::default();

    let books = lib.book_ids_by_hash()?;
    let present: HashSet<String> = books.keys().cloned().collect();
    let mut removed = HashSet::new();
    report.sent += diff_local(
        &mut state,
        &lib.snapshot()?,
        &present,
        &mut clock,
        &mut removed,
    );

    // Merge: per key, the newest stamp wins.
    let mut names: HashMap<String, String> = HashMap::new();
    for f in &fetched {
        names.insert(f.file.device.clone(), f.file.name.clone());
        for (key, e) in &f.file.entries {
            if key.len() > 512 || e.t.len() > 80 {
                continue;
            }
            clock.observe(&e.t);
            let newer = state.get(key).is_none_or(|s| e.t > s.stamp);
            if newer {
                state.insert(
                    key.clone(),
                    State {
                        value: if e.d { None } else { e.v.clone() },
                        deleted: e.d,
                        stamp: e.t.clone(),
                        applied: false,
                    },
                );
            }
        }
    }
    let mut known_names: HashMap<String, String> = lib
        .sync_devices()?
        .into_iter()
        .map(|d| (d.id, d.name))
        .collect();
    known_names.extend(names.clone());

    // Write waiting values into the library, shelves first.
    let mut waiting: Vec<String> = state
        .iter()
        .filter(|(_, s)| !s.applied)
        .map(|(k, _)| k.clone())
        .collect();
    waiting.sort_by_key(|k| (apply_rank(k), k.clone()));
    type Old = (Option<f64>, Option<String>);
    let old_progress: HashMap<i64, Old> = {
        let mut stmt = lib
            .conn
            .prepare("SELECT id, progress_frac, progress_loc FROM books")?;
        let m = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    (r.get::<_, Option<f64>>(1)?, r.get::<_, Option<String>>(2)?),
                ))
            })?
            .collect::<std::result::Result<HashMap<_, _>, _>>()?;
        m
    };
    {
        let tx = lib.conn.unchecked_transaction()?;
        let ap = Apply {
            tx: &tx,
            books: &books,
        };
        for key in &waiting {
            let st = state[key].clone();
            let parts: Vec<&str> = key.splitn(3, '/').collect();
            let res = match parts.as_slice() {
                ["s", uid, "name"] => ap.shelf_name(uid, &st, first_run)?,
                ["s", uid, field] => ap.shelf_field(uid, field, &st)?,
                ["b", hash, field] => {
                    let (r, id) = ap.book_field(hash, field, &st)?;
                    if let (Some(id), "progress", false) = (id, *field, st.deleted) {
                        let to = st
                            .value
                            .as_ref()
                            .and_then(|v| v.get("frac"))
                            .and_then(Value::as_f64);
                        let to_location = st
                            .value
                            .as_ref()
                            .and_then(|v| v.get("loc"))
                            .and_then(Value::as_str)
                            .map(String::from);
                        let (from, from_location) =
                            old_progress.get(&id).cloned().unwrap_or((None, None));
                        let moved = match (from, to) {
                            (Some(f), Some(t)) => (f - t).abs() > 0.001,
                            (None, Some(_)) => true,
                            _ => false,
                        };
                        let from_other = stamp_device(&st.stamp) != own;
                        if from_other && moved {
                            let title: String =
                                tx.query_row("SELECT title FROM books WHERE id = ?1", [id], |r| {
                                    r.get(0)
                                })?;
                            report.progress_moves.push(ProgressMove {
                                book_id: id,
                                title,
                                from,
                                from_location,
                                to,
                                to_location,
                                device: known_names
                                    .get(stamp_device(&st.stamp))
                                    .cloned()
                                    .unwrap_or_else(|| "another device".into()),
                            });
                        }
                    }
                    r
                }
                ["m", uid, hash] => ap.membership(uid, hash, &st)?,
                ["a", uid] => ap.annotation(uid, &st)?,
                _ => Applied::Done,
            };
            if let Applied::Done = res {
                if let Some(s) = state.get_mut(key) {
                    s.applied = true;
                }
                if before.get(key).map(|b| &b.stamp) != Some(&st.stamp) {
                    report.received += 1;
                }
            }
        }
        tx.commit()?;
    }

    // Writing remote values can change other local values (a deleted shelf
    // moves its sub-shelves up, an adopted shelf takes a new id): stamp those
    // too, so this run's upload already carries them.
    if !waiting.is_empty() {
        let books = lib.book_ids_by_hash()?;
        let present: HashSet<String> = books.keys().cloned().collect();
        report.sent += diff_local(
            &mut state,
            &lib.snapshot()?,
            &present,
            &mut clock,
            &mut removed,
        );
    }

    // Save the merged state.
    {
        let tx = lib.conn.unchecked_transaction()?;
        for (key, st) in &state {
            if before.get(key) == Some(st) {
                continue;
            }
            tx.execute(
                "INSERT INTO sync_state (key, value, deleted, stamp, applied) VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value, deleted = excluded.deleted,
                 stamp = excluded.stamp, applied = excluded.applied",
                params![
                    key,
                    st.value.as_ref().map(|v| v.to_string()),
                    st.deleted as i64,
                    st.stamp,
                    st.applied as i64
                ],
            )?;
        }
        tx.execute(
            "INSERT INTO sync_meta (key, value) VALUES ('clock', ?1)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            [clock.ms.to_string()],
        )?;
        for (id, name) in &names {
            if id != &own {
                tx.execute(
                    "INSERT INTO sync_meta (key, value) VALUES (?1, ?2)
                     ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                    params![format!("device:{id}"), name],
                )?;
            }
        }
        for f in &fetched {
            if let Some(e) = &f.etag {
                tx.execute(
                    "INSERT INTO sync_meta (key, value) VALUES (?1, ?2)
                     ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                    params![format!("etag:{}", f.name), e],
                )?;
            }
        }
        // Books removed here by hand aren't downloaded again by file sync;
        // importing one again lifts that.
        for h in &removed {
            tx.execute(
                "INSERT OR IGNORE INTO sync_meta (key, value) VALUES (?1, '1')",
                [format!("skip:{h}")],
            )?;
        }
        tx.execute(
            "DELETE FROM sync_meta WHERE key LIKE 'skip:%'
             AND substr(key, 6) IN (SELECT file_hash FROM books)",
            [],
        )?;
        tx.execute(
            "INSERT OR IGNORE INTO sync_meta (key, value) VALUES ('synced_once', '1')",
            [],
        )?;
        tx.commit()?;
    }

    // This device's file: everything it knows.
    let file = DeviceFile {
        format: FORMAT,
        device: own.clone(),
        name: own_name,
        entries: state
            .into_iter()
            .map(|(k, s)| {
                (
                    k,
                    Entry {
                        v: if s.deleted { None } else { s.value },
                        d: s.deleted,
                        t: s.stamp,
                    },
                )
            })
            .collect(),
    };
    let json = serde_json::to_vec(&file).map_err(|e| Error::Invalid(e.to_string()))?;
    let hash: String = Sha256::digest(&json)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let upload = if force_upload || lib.meta_get("uploaded_hash")?.as_deref() != Some(&hash) {
        Some((format!("{DEVICES_DIR}/{own}{FILE_SUFFIX}"), gzip(&json)?))
    } else {
        None
    };
    lib.meta_set("pending_hash", &hash)?;
    report.devices = lib.sync_devices()?;
    report.finished_at = ms_to_rfc3339(wall_ms());
    Ok((report, upload))
}

/// Record that the upload `merge` asked for went through.
pub fn mark_uploaded(lib: &Library) -> Result<()> {
    if let Some(h) = lib.meta_get("pending_hash")? {
        lib.meta_set("uploaded_hash", &h)?;
    }
    lib.meta_set("last_sync", &now_rfc3339())?;
    Ok(())
}

/// When the last successful sync finished, if ever.
pub fn last_sync(lib: &Library) -> Result<Option<String>> {
    lib.meta_get("last_sync")
}

/// One whole sync run. Holds the library lock only while reading and
/// writing the database, not during network transfers.
pub fn sync(lib: &Mutex<Library>, transport: &dyn Transport) -> Result<SyncReport> {
    let busy = || Error::Invalid("library is busy".into());
    let (fetched, own_present) = fetch(lib, transport)?;
    let (mut report, upload) = {
        let mut l = lib.lock().map_err(|_| busy())?;
        merge(&mut l, fetched, !own_present)?
    };
    if let Some((path, bytes)) = upload {
        transport.put(&path, &bytes)?;
        report.uploaded = true;
    }
    mark_uploaded(&*lib.lock().map_err(|_| busy())?)?;
    Ok(report)
}

#[cfg(test)]
mod tests;
