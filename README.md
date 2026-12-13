# Library

A cross-platform ebook library and reader for Windows, macOS, Linux and Android.
It's like Calibre, with a cleaner UI. Built with a Rust core and a Tauri 2 shell.

## Formats

| Format | Import + metadata | Read |
|---|---|---|
| EPUB 2/3 | ✓ title, authors, series, description, cover | ✓ reflowable |
| MOBI / AZW3 (DRM-free) | ✓ | ✓ |
| FB2 / FBZ | ✓ incl. cover | ✓ |
| PDF | ✓ title/author | ✓ fixed layout |
| CBZ | ✓ ComicInfo.xml + first page as cover | ✓ |
| TXT | file name as title | ✓ (wrapped as FB2) |
| CBR | stored only | not yet (RAR) |

## Layout

```
crates/library-core   Rust: format detection, metadata, SQLite library, import, sources
src-tauri             Tauri 2 shell: commands exposed to the UI
ui/                   Plain HTML/CSS/JS front end (no bundler)
ui/vendor/foliate-js  Reader engine (MIT), git submodule
```

The library lives in the app data folder (`Library/` with `library.db`, `books/<id>/`, `covers/`).
Imported files are copied in and de-duplicated by SHA-256.

## Develop

Prerequisites: Rust (stable), Node 18+, and the Tauri system dependencies for your OS
(https://v2.tauri.app/start/prerequisites/).

```sh
git clone --recursive <repo-url>     # or: git submodule update --init
npm install
npm run dev                          # desktop app with hot reload
cargo test --workspace               # core tests
```

### Android

Install Android Studio, the SDK and NDK, and set `ANDROID_HOME` and `NDK_HOME`. Then:

```sh
rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android i686-linux-android
npm run android:init                 # once; generates src-tauri/gen/android
npm run android:dev                  # run on a device/emulator
npm run android:build                # release APK/AAB
```

### Command-line import

```sh
cargo run -p library-core --example import -- <library-dir> <file-or-folder>...
```

## Sources

`library_core::sources::Source` is a pluggable interface for places to find books.
Watched local folders are implemented. OPDS catalogs (Calibre content server, Kavita,
Komga, public feeds), Project Gutenberg and Standard Ebooks are planned.

## License

MIT. The foliate-js reader engine is MIT licensed by John Factotum.
