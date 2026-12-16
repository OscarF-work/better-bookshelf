# Security

## Reporting a problem

Please report security issues privately through GitHub's
[security advisory form](../../security/advisories/new) rather than in a public issue.

## How the app protects you

- **Books** are rendered by [foliate-js](https://github.com/johnfactotum/foliate-js) in
  frames. The app's Content Security Policy only allows the app's own script files
  (no inline or `blob:` scripts), so scripts inside an ebook don't run.
- **Imports** are limited in size, archive entries and XML depth and element count are
  capped, and files are stored under the app's own data folder.
- **Online sources** follow the rules in
  [docs/source-extensions.md](docs/source-extensions.md#safety-rules-the-app-enforces):
  credentials stay on the catalog's own server and never travel over plain HTTP to the
  internet, sources that aren't set up as local can't reach your local network (checked
  on the addresses actually connected to, including redirects and cover images), and
  extensions are data only.

- **Sync** stores your reading data only in the place you choose. WebDAV passwords never
  travel over plain HTTP to the internet (`http://` only works for addresses on your
  local network). The sync login is kept in the app's config folder, not the library
  folder, so copying a library doesn't copy the login.

## Known limitations

- The sync login (WebDAV password) is stored unencrypted in the app's config folder
  (`sync.json`), readable only by your user account on Linux and macOS. Use an app
  password where your service offers one. Sync files on the server are not encrypted.

- Source logins and API keys are stored unencrypted in the app's data folder, protected
  only by your user account's file permissions.
- A source you set up with a local address (for example a home server) can reach any
  address, local or public. Only add local sources you trust.
- The app's own UI passes file paths from the file picker and drag and drop to the
  native side. A script injected into the UI could ask it to import other files.
  The Content Security Policy is the defence here.
- The release workflow re-checks the draft release and its tag immediately before every
  change it makes, but a maintainer publishing the draft or moving the tag by hand in the
  instant between a check and its write can't be detected. Leave a running build's draft
  and tag alone.
