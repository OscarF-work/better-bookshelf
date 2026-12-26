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
| Audiobooks: M4B, M4A, MP3, OGG, Opus, FLAC | ✓ title, author, narrator, length, chapters, cover | ✓ player |

## Home

The app opens on Home, a calm dashboard rather than every book at once: the book you're reading, large, with Continue; up to three others you've started; a row of recently added books; and your shelves. With nothing started yet, it suggests the newest book you haven't opened. Search from Home to look through your whole library, and use All books in the sidebar for the full grid with sorting, layouts and selection. Right-click or long-press a book on Home for its options.

Every dialog, phone sheet and reader panel has an × in its corner to close it, as well as Esc or a click outside. On a phone the sidebar closes with its ×, a tap on the page beside it or a swipe to the left.

## Settings

Open **Settings** at the bottom of the sidebar (or press Ctrl/⌘+,). It slides in from the right:

- **Bookshelf theme**: colours for Home, your shelves, the sidebar and dialogs. Match system (Bookcloth by day, Night library by night), Bookcloth, Oxford, Leather, Parchment, Slate, Night library, Lamplight, Midnight and Black. Themes change colours only; the layout stays the same. The reader keeps its own themes under Aa.
- **Title font** for book titles, shelf names and headings: Literata, Georgia, Atkinson Hyperlegible, Hanken Grotesk or the system font.
- **Interface font** for everything else: Hanken Grotesk, Atkinson Hyperlegible or the system font.
- Shortcuts to Sync and Check for updates.

## Reading

- Themes: Paper, Sepia, Vellum, Library green, Dark, Lamplight, Black and your own colours, with an option to follow the system's light and dark mode.
- Fonts (Literata and Atkinson Hyperlegible are built in), size, line, paragraph, letter and word spacing, bolder text, margins, page width, one or two pages, or scrolling.
- Highlights in four colours or underlined, notes, and bookmarks, kept in the library database. Export them as Markdown.
- Footnotes open in a popup. Select a word to look it up on Wiktionary and Wikipedia.
- Read aloud with the system's voices, with a sleep timer (desktop).
- The footer shows percent, time left in the chapter or book, page, or the clock. Chapter marks on the progress bar, and Back after a jump.
- Click or tap the middle of the page to hide the bars. Press ? for keyboard shortcuts.

## Listening

Audiobooks live beside your ebooks, on the same shelves and in the same series, with a headphone badge.

- Add an M4B, a folder of MP3s (one folder is one book, with CD1, CD2… folders joined) or a zip of audio files. Audible's protected AAX files can't be opened.
- The player has a chapter list, 0.5× to 3× speed remembered per book, skip back and forward, bookmarks with notes, and a sleep timer that can stop at the end of a chapter.
- A small player stays at the bottom while you browse your library.
- On Android, playback carries on in the background, with controls on the lock screen, in the notification and on headsets.
- Your place and bookmarks sync like reading progress. The audio files themselves are never uploaded: add the same files on each device and your place follows.

On Linux, playback uses GStreamer. The `.deb` installs what it needs; on Fedora you may need to add an AAC plugin for M4B files.

## Organizing

- Shelves: make your own (School, Summer reads…) with a colour. A book can sit on as many shelves as you like; deleting a shelf never deletes books.
- Shelves inside shelves: choose New shelf inside from a shelf's menu, or drag a shelf onto the middle of another in the sidebar (the edges reorder). Fold a shelf's sub-shelves away with its arrow. A shelf shows its sub-shelves as small bookcases above its own books, and searching a shelf searches its sub-shelves too. Deleting a shelf moves its sub-shelves up a level.
- Series: books whose details name the same series stack into one pile, with the next book to read in front. Open a stack to see the series in reading order, with Continue for the next book. Turn stacking off with the stack button in the toolbar. Select books and choose Put in a series to make or join a series and number them; drag books within an open series (or use Earlier and Later) to change the order. Series in the sidebar lists them all.
- Select several books with Ctrl/⌘-click, Shift-click, dragging a box across covers, the Select button, or a long-press on a phone. Then add them to a shelf, move them between shelves, hide them, mark them finished, tag or delete them.
- Drag books onto a shelf in the sidebar (hold Shift to move them from the shelf you're in). Drag shelves to reorder them.
- Give a book your own cover: open its details and choose Upload image under Cover (PNG or JPEG, up to 20 MB). The original is kept, so you can go back to it.
- Right-click a book, a shelf or an empty spot for its options; on a phone use the ⋯ button or a long-press.
- Hidden books stay out of All books, shelves and search until you unhide them from Hidden.
- Ctrl/⌘+A selects everything shown, Esc clears the selection, Delete deletes it after asking.

## Sync

Keep your place, highlights, notes, bookmarks, shelves, series, finished and hidden books and edited book details the same on every device. Covers you upload stay on the device you added them on. Click **Sync** at the bottom of the sidebar and choose where to sync:

- **Google Drive**: sign in with Google; files go to a hidden app folder only Better Bookshelf can see. Available in builds made with a Google OAuth client (see below).
- **WebDAV server**: Nextcloud, ownCloud, Koofr, Synology and others. Works on desktop and Android.
- **Cloud folder** (desktop): any folder that Dropbox, OneDrive, iCloud Drive or Syncthing keeps in sync.

There is no Better Bookshelf server: each device writes one small file to a `devices/` folder in the place you choose and reads the others'. When two devices disagree the newest change wins, per item, so highlights made on two devices are both kept. If another device moves a book back, a message offers to keep your place. Books are matched by their file's fingerprint. Turn on **Also sync book files** to upload each book once (to `books/<fingerprint>`) and have new books appear on your other devices; otherwise add the same file on each device and its notes and place follow. Removing a book from one device leaves it on the others, and it isn't downloaded there again.


```
crates/library-core   Rust: format detection, metadata, SQLite library, import, sources
crates/tauri-plugin-audiobook   Android background audio (Kotlin, Media3)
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
for your Patrons Circle email). Any OPDS catalog (OPDS 1 Atom or OPDS 2 JSON) can be added by address, such as a
Calibre content server, Kavita, Komga or a public library feed.

Other catalogs can be added with *source extensions*: small JSON files that describe a
catalog and its settings. An extension can also describe an ordinary website with a search
page and no catalog feed (`"kind": "web"`): CSS selectors say where the title, author, cover
and download links are. See [docs/source-extensions.md](docs/source-extensions.md).

See [SECURITY.md](SECURITY.md) for how the app handles logins and untrusted content.

## License

MIT. The foliate-js reader engine is MIT licensed by John Factotum. The Literata, Hanken Grotesk and Atkinson Hyperlegible fonts in `ui/fonts` are under the SIL Open Font License.

## Releases

`.github/workflows/release.yml` builds installers and attaches them to a draft GitHub release:
Windows `.exe` (NSIS) and `.msi`, macOS universal `.dmg`, Linux `.AppImage`, `.deb` and `.rpm`, and an Android `.apk`.
It runs when you push to the `release` branch (`git push origin main:release`), push a tag like `v0.1.0`, or start it from the Actions tab.

The release is named after the version in `src-tauri/tauri.conf.json`. Each run replaces the draft's
files with its own build and pins the draft to that commit, and stops if the release is already published.
Bump the version before building the next release. While a build is running, leave its draft and tag
alone: the script re-checks before every change, but publishing by hand mid-run can still race it.

Android signing: add repository secrets `ANDROID_KEYSTORE_BASE64` (the keystore file, base64 encoded),
`ANDROID_KEYSTORE_PASSWORD` and `ANDROID_KEY_ALIAS`. Android only installs a new APK over the installed app
when both are signed with the same key, so every release must use that one keystore: keep a backup of it,
because losing it means every phone has to uninstall the app to get the next version. The build stops if the
secrets are missing, or if the key's certificate doesn't match the SHA-256 fingerprint in
`src-tauri/android-signing-cert.sha256`. Releases up to 0.5.0 were each signed with a different throwaway key.

### Website and Google sign-in

`docs/index.html` and `docs/privacy.html` are the app's public home page and privacy policy, served by
GitHub Pages from `docs/` on `main` at <https://oscarf-work.github.io/better-bookshelf/>. Google needs both
links on the OAuth client's Branding page before the client can be set to **In production**. Keep it in
production: while it's in **Testing**, Google ends every sign-in after 7 days and sync stops until the
reader signs in again. Update the privacy policy when the app starts storing or sending something new.

### In-app updates

Installed copies check for a new version once a day (and from **Check for updates** at the bottom of the
sidebar). They read `latest.json` from the newest *published* release, so nothing changes for users until
you publish a draft.

- **Desktop** (Windows, macOS, Linux): the app downloads the update for its own installer type, checks its
  signature, installs it over itself and restarts. On Windows the installer shows a progress window and
  needs no clicks. The library and settings are kept.
- **Android**: the app opens the new release's `.apk` in the browser; opening the download installs it
  over the existing app, keeping the library. That only works when every release is signed with the same
  Android key, so set the Android signing secrets above.

The update files are signed with the updater key. Its public half is `plugins.updater.pubkey` in
`src-tauri/tauri.conf.json`; the private half goes in the repository secret `TAURI_SIGNING_PRIVATE_KEY`
(the whole contents of the `.key` file; it has no password, so `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` is
optional). The release workflow refuses to build without it. Keep a backup of the private key somewhere
safe and never commit it: if it is lost, installed copies can no longer update and have to be reinstalled
by hand once with a build carrying a new public key.

The workflow builds with `src-tauri/tauri.updater.conf.json`, which turns on the signed update bundles
(`.sig` files next to the installers, plus `Better Bookshelf.app.tar.gz` for macOS).
`scripts/update-manifest.mjs` turns those into `latest.json`, which is attached with the installers.
Local `npm run build` builds skip all of this and need no key.

Copies installed from v0.1.0 predate the updater: they need to install the first release that has it by
hand once.
