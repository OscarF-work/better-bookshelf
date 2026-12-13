# Better Bookshelf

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

## Finding books

**Find books** in the sidebar searches and browses online catalogs and adds books to your
library in one step. Project Gutenberg and Standard Ebooks are built in (Standard Ebooks asks
for your Patrons Circle email). Any OPDS catalog can be added by address, such as a Calibre
content server, Kavita, Komga or a public library feed.

Other catalogs can be added with *source extensions*: small JSON files that describe a
catalog and its settings. See [docs/source-extensions.md](docs/source-extensions.md).

See [SECURITY.md](SECURITY.md) for how the app handles logins and untrusted content.

## License

MIT. The foliate-js reader engine is MIT licensed by John Factotum. The Literata and Hanken Grotesk fonts in `ui/fonts` are under the SIL Open Font License.

## Releases

`.github/workflows/release.yml` builds installers and attaches them to a draft GitHub release:
Windows `.exe` (NSIS) and `.msi`, macOS universal `.dmg`, Linux `.AppImage`, `.deb` and `.rpm`, and an Android `.apk`.
It runs when you push to the `release` branch (`git push origin main:release`), push a tag like `v0.1.0`, or start it from the Actions tab.

The release is named after the version in `src-tauri/tauri.conf.json`. Each run replaces the draft's
files with its own build and pins the draft to that commit, and stops if the release is already published.
Bump the version before building the next release. While a build is running, leave its draft and tag
alone: the script re-checks before every change, but publishing by hand mid-run can still race it.

Android signing: add repository secrets `ANDROID_KEYSTORE_BASE64`, `ANDROID_KEYSTORE_PASSWORD` and
`ANDROID_KEY_ALIAS`. Without them the APK is signed with a throwaway key, so each new build has to be
uninstalled before installing the next.
