# Source extensions

Better Bookshelf can find books in online catalogs. It ships with Project Gutenberg
and Standard Ebooks, and you can add any OPDS catalog by address from
**Find books › Add a source**. Both OPDS versions work: OPDS 1.x (Atom XML) and
OPDS 2.0 (JSON, `application/opds+json`). The app tells them apart by what the server
sends, so you don't choose a version anywhere.

A *source extension* is a small JSON file that describes a catalog, the settings it
needs, and how to send credentials. Extensions are data, not code: the app's own
OPDS client does the fetching, so an extension can't run anything on your device.
Install one from **Add a source › Choose extension file…**. Only install extensions
from people you trust, and only use catalogs you have the right to download from.

## Format

```json
{
  "id": "home-calibre",
  "name": "Home Calibre",
  "description": "Books from the Calibre server on my NAS",
  "version": "1",
  "homepage": "https://example.org",
  "kind": "opds",
  "catalog": "{settings.url}",
  "search": "{settings.url}/search?query={searchTerms}",
  "settings": [
    { "key": "url", "label": "Server address", "type": "url", "required": true,
      "help": "For example http://calibre.local:8080/opds" },
    { "key": "username", "label": "Username", "type": "text" },
    { "key": "password", "label": "Password", "type": "password" }
  ],
  "auth": { "type": "basic", "username": "{settings.username}", "password": "{settings.password}" }
}
```

| Field | Required | Meaning |
|---|---|---|
| `id` | yes | 1–64 characters of `a-z`, `0-9`, `-`, `_`. Installing a file with the same id updates it. Built-in ids can't be replaced. |
| `name` | yes | Shown in the sidebar. |
| `description`, `version`, `homepage` | no | Shown on the source page. |
| `kind` | no | Only `"opds"`, which covers both OPDS 1.x (Atom XML) and OPDS 2.0 (JSON) catalogs. |
| `catalog` | yes | URL of the root catalog feed. Must be `http(s)://…` or start with `{settings.…}`. |
| `search` | no | Search URL with `{searchTerms}`. Without it the app uses the catalog's own search link (see below). |
| `settings` | no | Fields the user fills in. `type` is `text`, `password` or `url`. Password values are never shown again after saving. |
| `auth` | no | `{"type":"none"}` (default), `{"type":"basic","username":…,"password":…}` or `{"type":"header","name":"X-Api-Key","value":"{settings.key}"}`. |

### Placeholders

- `{searchTerms}`: the user's search, URL-encoded.
- `{settings.KEY}`: a setting value. URL-encoded inside URLs, except when it starts the
  URL, so a setting can hold the server address (`"{settings.url}/search?q={searchTerms}"`).
- OpenSearch optional parameters such as `{startPage?}` are left empty.

### OPDS 2 catalogs

An OPDS 2 feed is JSON. The app reads its `navigation` links, its `publications` (title,
authors, description, cover from `images`, and download links with an
`http://opds-spec.org/acquisition…` rel), its `groups` (shown as titled sections, with
**See all** when the group has its own link), and `next` links for more pages. Relative
links are resolved against the address of the page they came from. A single publication
document (`application/opds-publication+json`) opens as a one-book page.

When an extension has no `search` field, the app uses the feed's `search` link. OPDS 2
search links are URI templates such as `"search.json{?query}"`; the app fills in
`query` (other variables such as `title` or `author` are left out) and resolves the
result against the feed's address. Search links that point at an OpenSearch description,
or that use `{searchTerms}`, work too.

If a catalog address returns something that is neither kind of feed, the error says what
came back (a web page, JSON that isn't an OPDS feed, XML that isn't a feed, or another
type) instead of a parser message.

### Safety rules the app enforces

- These rules are the same for OPDS 1 and OPDS 2 catalogs.
- Only `http` and `https` URLs are fetched, and addresses can't carry a login
  (`https://user:pass@…`). Put logins in settings.
- Credentials are sent only to the catalog's own server (same scheme, host and port),
  including across redirects. Links to other servers are fetched without them.
- A login is never sent over plain `http://` to the internet. Plain `http` with a login
  only works for servers on your own network, like a home Calibre server.
- A source can reach your local network only if its catalog address is written as a
  local address: a private IP such as `192.168.1.10`, or a local-only name ending in
  `.local`, `.lan`, `.home.arpa` or `.internal`. Every other source is checked on the
  exact addresses it connects to, so a public catalog (or a link or redirect inside
  it, or a cover image) can't reach `localhost` or other devices on your network.
- Cover thumbnails are fetched by the app under the same rules, not by the page.
- `password` settings can only be used in `auth`, never inside `catalog` or `search`
  addresses. This protection depends on the field being declared `password`. Search
  templates that a catalog advertises itself only receive the search terms, never your
  settings.
- Saved settings carry over to a new version of an extension only if it keeps the same
  addresses and `auth` and keeps its password fields as passwords. Otherwise they are
  cleared and you enter them again.
- Catalog pages are limited to 8 MB and 2 minutes, downloads to 512 MB and 30 minutes,
  counted across redirects.
- Downloaded files go through the normal import, so only supported book formats are added.
- Settings are stored in `Library/sources/settings.json` in the app's data folder
  (readable only by your user on Linux and macOS). They are not encrypted, so anyone
  with access to your user account can read them.

See [`examples/home-calibre.json`](examples/home-calibre.json) for a ready-to-edit file.
