# Source extensions

Better Bookshelf can find books in online catalogs. It ships with Project Gutenberg
and Standard Ebooks, and you can add any OPDS catalog by address from
**Find books › Add a source**. Both OPDS versions work: OPDS 1.x (Atom XML) and
OPDS 2.0 (JSON, `application/opds+json`). The app tells them apart by what the server
sends, so you don't choose a version anywhere.

A *source extension* is a small JSON file that describes a catalog, the settings it
needs, and how to send credentials. There are two kinds:

- **OPDS** (`"kind": "opds"`, the default) for catalogs with an OPDS feed.
- **Web page** (`"kind": "web"`, since 0.4.0) for sites that only have an ordinary search
  page. The extension says, with CSS selectors, where each result's title, author, cover
  and download link are. See [Web page sources](#web-page-sources).

Extensions are data, not code: the app's own OPDS client and HTML reader do the
fetching, so an extension can't run anything on your device.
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
| `kind` | no | `"opds"` (default) covers both OPDS 1.x (Atom XML) and OPDS 2.0 (JSON) catalogs. `"web"` is a web page source. |
| `catalog` | OPDS: yes | URL of the root catalog feed. Must be `http(s)://…` or start with `{settings.…}`. Optional for web sources. |
| `search` | no | Search URL with `{searchTerms}`. Without it the app uses the catalog's own search link (see below). |
| `results`, `book` | web only | Where books are on the site's pages. See [Web page sources](#web-page-sources). |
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

## Web page sources

Some archives have no OPDS feed, only a search page in the browser. Calibre reaches these
with Python plugins; Better Bookshelf uses a `"kind": "web"` extension instead. It gives
the search address and a few CSS selectors that say where things are on the page. The
app fetches the page, reads those parts out, and shows the results like any catalog.

```json
{
  "id": "standard-ebooks-web",
  "name": "Standard Ebooks (website)",
  "kind": "web",
  "catalog": "https://standardebooks.org/ebooks",
  "search": "https://standardebooks.org/ebooks?query={searchTerms}",
  "results": {
    "item": "ol.ebooks-list > li",
    "title": "p:not(.author) > a > span",
    "authors": "p.author [property='schema:name']",
    "cover": "img",
    "link": "p:not(.author) > a",
    "next": "nav.pagination > a:last-of-type[href]"
  },
  "book": {
    "title": "h1[property='schema:name']",
    "authors": "[property='schema:author'] > [property='schema:name']",
    "downloads": "#download a[property='schema:contentUrl']"
  }
}
```

`settings`, `auth` and the placeholders work exactly as for OPDS sources.

### Pages

- **Results pages** are the `search` address (with the user's search filled in), the
  `catalog` address if there is one, and every `next` link. They are read with `results`.
- **Book pages** are the pages a result's `link` points to. They are read with `book`.
  Many sites only show download links on a book's own page; this is what `book` is for.

`catalog` is optional. With it, opening the source shows that page (for example a list of
new books). Without it, the source shows a search box and nothing else until you search.
A web source needs at least one of `catalog` and `search`.

### `results`

| Rule | Required | Read from | Meaning |
|---|---|---|---|
| `item` | yes | the page | Each element this matches is one result. A plain selector, no `@attribute`. |
| `title` | no | the item | The book's title. |
| `authors` | no | the item | Every match is one author (duplicates are dropped). |
| `summary` | no | the item | A short description. |
| `cover` | no | the item | Cover image. Reads `src` by default. |
| `link` | no | the item | The book's own page. Reads `href` by default. Only used when there are `book` rules. |
| `downloads` | no | the item | Download links right on the results page. Reads `href` by default. |
| `next` | no | the page | The next page of results. Reads `href` by default. |

A web source needs `results.downloads`, or `results.link` together with `book`.

### `book`

| Rule | Required | Meaning |
|---|---|---|
| `downloads` | yes | Download links. Reads `href` by default. |
| `title` | no | Falls back to the page's `og:title`, then its `<title>`. |
| `authors` | no | Every match is one author. |
| `summary` | no | Falls back to the page's `og:description`, then its `description` meta tag. |
| `cover` | no | Falls back to the page's `og:image`. Reads `src` by default. |

All `book` rules look in the whole page.

### Writing rules

A rule is a CSS selector, optionally followed by `@` and an attribute name:

- `".title"`: the text of the first element matching `.title`, with spaces tidied up.
- `"img.cover @data-src"`: the `data-src` attribute of that element. Any attribute works.
  For `srcset`, the first address in the list is used.
- `"@href"`: an attribute of the result element itself, for sites where each result is
  one `<a>` element.
- `"guid @text"`: the element's text, for a link or cover. XML feeds often hold an address
  as text (`<guid>https://…</guid>`) instead of in an attribute.
- `cover` reads `src`, and `link`, `downloads` and `next` read `href`, unless you name
  another attribute. Other rules read text.

The usual CSS selectors work: classes, ids, attributes (`a[href$='.epub']`,
`[property='schema:name']`), combinators (`>`, space, `+`, `~`), `:not()`,
`:first-child`, `:last-of-type`, `:nth-child()` and so on. A rule that matches nothing
leaves the field empty. A result with no title, link or download is skipped.

Rules are checked when the extension is installed: an invalid selector, a rule name the
app doesn't know (for example `download` instead of `downloads`), or a source with no way
to find downloads is refused with a message naming the rule.

Relative links are resolved against the page's address (after redirects) or its
`<base href>`. Only `http` and `https` links are kept, so a `javascript:` link is ignored.

### Download formats

The app works out each download's format from, in order: the link's `type` attribute
(`type="application/epub+zip"`), the file name in its address (`book.epub`,
`1342.epub3.images`, `book.kepub.epub`, `book.fb2.zip`), and the link's text ("Download
EPUB"). Links whose format it can't tell are shown as "Format not supported". When a book
has several downloads, EPUB is offered first.

Audiobooks work too (since 0.7.1): a single audio file such as `.m4b` or `.mp3`, or a `.zip`
of its chapters. When a book has one M4B, that is offered first. When it has several, they
are parts of a long book, so the zip is offered first and the parts are numbered. Sites that
only have a separate link for each chapter don't work well, because every link is added as its
own book.

### XML feeds

`results` can also read an XML feed or API answer, such as RSS. Use the element names as
selectors (`"item": "channel > item"`) and `@text` for addresses. OPDS feeds should use
`"kind": "opds"` instead.

### What web sources can't do

The app reads the HTML the server sends. It doesn't run the page's scripts, so it can't
read:

- sites that load their results with JavaScript after the page opens (if "View page
  source" in a browser doesn't show the results, a web source can't see them either);
- pages behind a captcha or a "checking your browser" screen;
- sites that need a multi-step login. A site that accepts a login cookie or an API key
  in a header can use `auth` with a `password` setting, for example
  `{"type":"header","name":"Cookie","value":"{settings.cookie}"}`.

### Writing one for a new site

1. Search the site in a browser and open the developer tools on a result.
2. Find an element that wraps each result (often an `li` or `article`). That's `item`.
3. Inside it, find the title, author and cover, and the link to the book's page.
4. Open a book's page and find its download links. That's `book.downloads`.
5. If there is a "Next" link, add `next`.
6. Install the file and try a search. Installing the same `id` again updates it.

Only write web sources for sites you have the right to download from, such as public-domain
collections or archives that offer free downloads. Please respect each site's terms.

See [`examples/standard-ebooks-web.json`](examples/standard-ebooks-web.json) and
[`examples/gutenberg-web.json`](examples/gutenberg-web.json) for working examples.

### Audiobook extensions

These need 0.7.1 or later:

| File | Site | Notes |
|---|---|---|
| [`librivox-audiobooks.json`](examples/librivox-audiobooks.json) | LibriVox | Searches titles, in every language. |
| [`internet-archive-audiobooks.json`](examples/internet-archive-audiobooks.json) | Internet Archive | LibriVox's English recordings. Searches titles, authors and descriptions, and opens on the most downloaded. |
| [`storynory-audiobooks.json`](examples/storynory-audiobooks.json) | Storynory | Children's stories, one MP3 each. |

## Safety rules the app enforces

- These rules are the same for OPDS 1, OPDS 2 and web page sources.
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
  `kind`, addresses and `auth` and keeps its password fields as passwords. Otherwise they are
  cleared and you enter them again.
- For web sources, the address the rules start from is `catalog`, or `search` if there
  is no `catalog`. Logins go only to that server, and the local network is reachable only
  if that address is a local one.
- Web pages are only read for text and links. Their scripts, styles and images are never
  run or loaded; covers are fetched separately under the rules above.
- Catalog and web pages are limited to 8 MB and 2 minutes, downloads to 512 MB and 30 minutes,
  counted across redirects.
- Downloaded files go through the normal import, so only supported book formats are added.
- Settings are stored in `Library/sources/settings.json` in the app's data folder
  (readable only by your user on Linux and macOS). They are not encrypted, so anyone
  with access to your user account can read them.

See [`examples/home-calibre.json`](examples/home-calibre.json) for a ready-to-edit OPDS
file, and the web examples above.
