# Source extensions

Better Bookshelf can find books in online catalogs. It ships with Project Gutenberg
and Standard Ebooks, and you can add any OPDS catalog by address from
**Find books › Add a source**.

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
      "help": "For example http://192.168.1.10:8080/opds" },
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
| `kind` | no | Only `"opds"` (OPDS 1.x Atom catalogs) for now. |
| `catalog` | yes | URL of the root catalog feed. Must be `http(s)://…` or start with `{settings.…}`. |
| `search` | no | Search URL with `{searchTerms}`. Without it the app uses the catalog's own OpenSearch link. |
| `settings` | no | Fields the user fills in. `type` is `text`, `password` or `url`. Password values are never shown again after saving. |
| `auth` | no | `{"type":"none"}` (default), `{"type":"basic","username":…,"password":…}` or `{"type":"header","name":"X-Api-Key","value":"{settings.key}"}`. |

### Placeholders

- `{searchTerms}`: the user's search, URL-encoded.
- `{settings.KEY}`: a setting value. URL-encoded inside URLs, except when it starts the
  URL, so a setting can hold the server address (`"{settings.url}/search?q={searchTerms}"`).
- OpenSearch optional parameters such as `{startPage?}` are left empty.

### Safety rules the app enforces

- Only `http` and `https` URLs are fetched.
- Credentials are sent only to the catalog's own server (same scheme, host and port).
  Links to other servers are fetched without them.
- Catalog pages are limited to 8 MB and downloads to 512 MB.
- Downloaded files go through the normal import, so only supported book formats are added.
- Settings are stored in `Library/sources/settings.json` in the app's data folder.

See [`examples/home-calibre.json`](examples/home-calibre.json) for a ready-to-edit file.
