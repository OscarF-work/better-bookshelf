//! Import files or folders into a library from the command line:
//! `cargo run -p library-core --example import -- <library-dir> <path>...`

use std::path::PathBuf;

use library_core::import::{import_file, scan_folder, ImportOutcome};
use library_core::Library;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let root = args.next().ok_or("usage: import <library-dir> <path>...")?;
    let mut lib = Library::open(root)?;
    for p in args.map(PathBuf::from) {
        let files = if p.is_dir() { scan_folder(&p) } else { vec![p] };
        for f in files {
            match import_file(&mut lib, &f) {
                ImportOutcome::Added { book } => {
                    println!("added   {} ({})", book.title, book.format.as_str())
                }
                ImportOutcome::Duplicate { path, .. } => println!("dup     {path}"),
                ImportOutcome::Failed { path, error } => println!("failed  {path}: {error}"),
            }
        }
    }
    Ok(())
}
