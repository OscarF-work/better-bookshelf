//! Import files or folders into a library from the command line:
//! `cargo run -p library-core --example import -- <library-dir> <path>...`

use std::path::PathBuf;
use std::sync::Mutex;

use library_core::import::{import_paths, ImportOutcome, Origin};
use library_core::Library;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let root = args.next().ok_or("usage: import <library-dir> <path>...")?;
    let lib = Mutex::new(Library::open(root)?);
    let paths: Vec<PathBuf> = args.map(PathBuf::from).collect();
    for o in import_paths(&lib, &paths, Origin::User, |_| {}) {
        match o {
            ImportOutcome::Added { book } => {
                println!("added   {} ({})", book.title, book.format.as_str())
            }
            ImportOutcome::Duplicate { path, .. } => println!("dup     {path}"),
            ImportOutcome::Failed { path, error } => println!("failed  {path}: {error}"),
        }
    }
    Ok(())
}
