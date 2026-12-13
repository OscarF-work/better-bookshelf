import { api, isAndroid, isMobile } from './api.js'
import { $, $$, h, toast, debounce, coverColor, pct, prefs } from './util.js'

const FORMAT_LABELS = {
  epub: 'EPUB', pdf: 'PDF', mobi: 'MOBI', azw3: 'AZW3', fb2: 'FB2', fbz: 'FB2 (zip)',
  cbz: 'Comics (CBZ)', cbr: 'Comics (CBR)', txt: 'Text',
}

const state = {
  shelf: 'all', // 'all' | 'reading' | 'format:epub' | 'tag:x'
  search: '',
  sort: prefs.get('sort', 'recently_added'),
  layout: prefs.get('layout', 'grid'),
  books: [],
  selected: null,
  extensions: [],
}

let onOpenBook = () => {}

export async function initLibrary({ openBook }) {
  onOpenBook = openBook
  const info = await api.info()
  state.extensions = info.extensions

  $('#sort').value = state.sort
  setLayout(state.layout)

  $('#search').addEventListener('input', debounce(e => {
    state.search = e.target.value
    refresh()
  }, 150))
  $('#sort').addEventListener('change', e => {
    state.sort = e.target.value
    prefs.set('sort', state.sort)
    refresh()
  })
  $('#layout-grid').onclick = () => setLayout('grid')
  $('#layout-list').onclick = () => setLayout('list')
  $('#import-files').onclick = importFiles
  $('#empty-import').onclick = importFiles
  // The folder picker is not supported on Android/iOS.
  $('#import-folder').hidden = isMobile
  $('#import-folder').onclick = importFolder
  $('#details-close').onclick = closeDetails
  $('#menu-btn').onclick = () => $('#sidebar').classList.toggle('open')
  $('#shelves').addEventListener('click', e => {
    const b = e.target.closest('[data-shelf]')
    if (b) selectShelf(b.dataset.shelf)
  })

  api.onImportProgress(({ done, total, title }) => {
    const el = $('#import-status')
    el.hidden = done >= total
    el.textContent = `Importing ${done} of ${total}${title ? `: ${title}` : ''}`
  })

  // Desktop drag & drop of files and folders.
  api.onDragDrop(async p => {
    const main = $('#library-main')
    if (p.type === 'enter' || p.type === 'over') main.classList.add('dragging')
    else main.classList.remove('dragging')
    if (p.type === 'drop' && p.paths?.length && !$('#library-view').hidden) {
      try {
        report(await api.importPaths(p.paths))
      } catch (e) {
        toast(`Import failed: ${e}`)
      }
    }
  }).catch(() => {})

  await refresh()

  // Books opened from the OS (file associations): one pending from launch,
  // and later ones delivered as events while running.
  api.onOpenBook(id => openById(id)).catch(() => {})
  try {
    const pending = await api.takePendingOpen()
    if (pending != null) openById(pending)
  } catch (e) {
    console.warn('take_pending_open unavailable', e)
  }
}

async function openById(id) {
  try {
    const book = await api.getBook(id)
    closeDetails()
    await onOpenBook(book)
  } catch (e) {
    toast(`Could not open book: ${e}`)
  }
}

/** Re-fetch so the reader resumes at the latest saved position. */
async function openFresh(book) {
  let fresh = book
  try {
    fresh = await api.getBook(book.id)
  } catch (e) {
    toast(`Could not open book: ${e}`)
    return
  }
  await onOpenBook(fresh)
}

function setLayout(layout) {
  state.layout = layout
  prefs.set('layout', layout)
  $('#books').className = layout
  $('#layout-grid').classList.toggle('active', layout === 'grid')
  $('#layout-list').classList.toggle('active', layout === 'list')
}

function selectShelf(shelf) {
  document.dispatchEvent(new CustomEvent('shelf-selected'))
  state.shelf = shelf
  $$('.shelf').forEach(b => b.classList.toggle('active', b.dataset.shelf === shelf))
  $('#sidebar').classList.remove('open')
  refresh()
}

function currentQuery() {
  const q = { search: state.search || null, sort: state.sort, format: null, tag: null }
  if (state.shelf === 'reading') q.sort = 'recently_opened'
  if (state.shelf.startsWith('format:')) q.format = state.shelf.slice(7)
  if (state.shelf.startsWith('tag:')) q.tag = state.shelf.slice(4)
  return q
}

export async function refresh() {
  try {
    let books = await api.listBooks(currentQuery())
    if (state.shelf === 'reading') books = books.filter(b => b.last_opened_at && (b.progress?.fraction ?? 0) < 0.99)
    state.books = books
    renderBooks()
    await renderShelves()
  } catch (e) {
    toast(`Could not load library: ${e}`)
  }
}

async function renderShelves() {
  const all = state.search || state.shelf !== 'all' ? await api.listBooks({}) : state.books
  const counts = {}
  for (const b of all) counts[b.format] = (counts[b.format] ?? 0) + 1
  const fmt = $('#format-shelves')
  fmt.replaceChildren(...Object.keys(FORMAT_LABELS).filter(f => counts[f]).map(f =>
    shelfButton(`format:${f}`, FORMAT_LABELS[f], counts[f])))
  const tags = await api.allTags()
  $('#tag-shelves').replaceChildren(...tags.map(([t, n]) => shelfButton(`tag:${t}`, t, n)))
  if (!tags.length) $('#tag-shelves').append(h('div', { class: 'shelf muted' }, 'Tag books from their details'))
}

function shelfButton(shelf, label, count) {
  return h('button', {
    class: `shelf${state.shelf === shelf ? ' active' : ''}`,
    'data-shelf': shelf,
    onclick: () => selectShelf(shelf),
  }, h('span', {}, label), h('span', { class: 'count' }, count))
}

function coverEl(book) {
  const cover = h('div', { class: 'cover' })
  if (book.cover_path) {
    const img = h('img', { src: api.fileUrl(book.cover_path), loading: 'lazy', alt: '' })
    img.onerror = () => img.replaceWith(placeholder(book))
    cover.append(img)
  } else {
    cover.append(placeholder(book))
  }
  const f = book.progress?.fraction
  if (f > 0 && f < 0.995) cover.append(h('span', { class: 'ribbon', title: `${pct(f)} read` }))
  return cover
}

function placeholder(book) {
  return h('div', { class: 'placeholder', style: { '--cloth': coverColor(book.title + book.authors.join()) } },
    h('div', { class: 't' }, book.title),
    book.authors.length ? h('div', { class: 'a' }, book.authors[0]) : null)
}

function shelfName() {
  if (state.shelf === 'reading') return 'Continue reading'
  if (state.shelf.startsWith('format:')) return FORMAT_LABELS[state.shelf.slice(7)] ?? state.shelf.slice(7)
  if (state.shelf.startsWith('tag:')) return state.shelf.slice(4)
  return 'All books'
}

function renderContinue() {
  const sec = $('#continue')
  const reading = state.shelf === 'all' && !state.search
    ? state.books
      .filter(b => b.last_opened_at && (b.progress?.fraction ?? 0) > 0 && b.progress.fraction < 0.995)
      .sort((a, b) => b.last_opened_at.localeCompare(a.last_opened_at))
      .slice(0, 3)
    : []
  sec.hidden = !reading.length
  sec.querySelector('.strip').replaceChildren(...reading.map(book => h('button', {
    class: 'resume',
    onclick: () => openFresh(book),
  },
  coverEl(book),
  h('div', { class: 'resume-meta' },
    h('div', { class: 'title' }, book.title),
    h('div', { class: 'author' }, book.authors.join(', ') || 'Unknown author'),
    h('div', { class: 'bar', role: 'progressbar', 'aria-valuenow': Math.round(book.progress.fraction * 100), 'aria-valuemin': 0, 'aria-valuemax': 100 },
      h('i', { style: { width: pct(book.progress.fraction) } })),
    h('div', { class: 'pct-label' }, `${pct(book.progress.fraction)} read`)))))
}

function renderBooks() {
  const list = $('#books')
  const n = state.books.length
  $('#shelf-title').textContent = state.search ? `Results for “${state.search}”` : shelfName()
  $('#shelf-count').textContent = `${n} ${n === 1 ? 'book' : 'books'}`
  renderContinue()
  const empty = !state.books.length && !state.search && state.shelf === 'all'
  $('#empty').hidden = !empty
  $('.shelf-head').hidden = empty
  list.hidden = empty
  list.replaceChildren(...state.books.map(book => h('button', {
    class: 'card',
    onclick: e => (e.target.closest('.info') ? showDetails(book.id) : onOpenBook(book)),
    oncontextmenu: e => { e.preventDefault(); showDetails(book.id) },
  },
  coverEl(book),
  h('span', { class: 'info', title: 'Details', role: 'button', 'aria-label': 'Details' },
    h('span', { 'aria-hidden': 'true' }, '⋯')),
  h('div', { class: 'meta' },
    h('div', { class: 'title' }, book.title),
    h('div', { class: 'author' }, book.authors.join(', ') || 'Unknown author')),
  h('span', { class: 'fmt' }, book.format),
  h('span', { class: 'pct' }, book.progress ? pct(book.progress.fraction) : ''))))
  if (!state.books.length && !empty) list.append(h('p', { class: 'no-match' }, state.search ? 'No books match that search. Try a title, author, series or tag.' : 'No books on this shelf yet.'))
}

async function showDetails(id) {
  const book = await api.getBook(id)
  state.selected = book
  const body = $('#details-body')
  const fmtSize = n => n > 1048576 ? `${(n / 1048576).toFixed(1)} MB` : `${Math.ceil(n / 1024)} KB`
  body.replaceChildren(...[
    h('div', { class: 'big-cover' }, coverEl(book)),
    h('h2', {}, book.title),
    h('div', { class: 'by' }, book.authors.join(', ') || 'Unknown author'),
    h('div', { class: 'actions' },
      h('button', { class: 'primary', onclick: () => openFresh(book) }, book.progress ? `Resume at ${pct(book.progress.fraction)}` : 'Read'),
      h('button', { onclick: () => editDetails(book) }, 'Edit')),
    book.description ? h('p', { class: 'desc' }, book.description) : null,
    h('dl', {},
      book.series ? [h('dt', {}, 'Series'), h('dd', {}, `${book.series}${book.series_index != null ? ` #${book.series_index}` : ''}`)] : null,
      book.publisher ? [h('dt', {}, 'Publisher'), h('dd', {}, book.publisher)] : null,
      book.language ? [h('dt', {}, 'Language'), h('dd', {}, book.language)] : null,
      book.tags.length ? [h('dt', {}, 'Tags'), h('dd', {}, book.tags.join(', '))] : null,
      h('dt', {}, 'Format'), h('dd', {}, `${book.format.toUpperCase()}, ${fmtSize(book.file_size)}`),
      h('dt', {}, 'Added'), h('dd', {}, new Date(book.added_at).toLocaleDateString())),
    h('p', {}, h('button', { class: 'danger', onclick: () => removeBook(book) }, 'Remove from library')),
  ].filter(Boolean))
  $('#details').hidden = false
}

function editDetails(book) {
  const field = (label, name, value, tag = 'input', attrs = {}) => h('label', {}, label,
    tag === 'textarea' ? h('textarea', { name, ...attrs }, value ?? '') : h('input', { name, value: value ?? '', ...attrs }))
  const commaList = s => s.split(',').map(x => x.trim()).filter(Boolean)
  const lineList = s => s.split(/\r?\n/).map(x => x.trim()).filter(Boolean)
  const sameList = (a, b) => a.length === b.length && a.every((x, i) => x === b[i])
  const form = h('form', {
    onsubmit: async e => {
      e.preventDefault()
      const d = new FormData(form)
      const str = k => String(d.get(k) ?? '')
      const patch = {}

      const title = str('title').trim()
      if (title && title !== book.title) patch.title = title

      const authors = lineList(str('authors'))
      if (!sameList(authors, book.authors)) patch.authors = authors

      const tags = commaList(str('tags'))
      if (!sameList(tags, book.tags)) patch.tags = tags

      for (const k of ['series', 'publisher', 'language', 'description']) {
        const v = k === 'description' ? str(k) : str(k).trim()
        if (v !== (book[k] ?? '')) patch[k] = v
      }

      const idxRaw = str('series_index').trim()
      if (idxRaw) {
        const idx = Number(idxRaw)
        if (!Number.isFinite(idx) || idx < 0) {
          toast('Number in series must be a non-negative number, or empty.')
          form.elements.series_index.focus()
          return
        }
        if (idx !== book.series_index) patch.series_index = idx
      } else if (book.series_index != null) {
        patch.clear_series_index = true
      }

      if (!Object.keys(patch).length) {
        showDetails(book.id)
        return
      }
      try {
        await api.updateMetadata(book.id, patch)
      } catch (err) {
        toast(`Could not save: ${err}`)
        return
      }
      toast('Saved')
      await refresh()
      showDetails(book.id)
    },
  },
  field('Title', 'title', book.title),
  field('Authors (one per line)', 'authors', book.authors.join('\n'), 'textarea', { rows: Math.max(2, book.authors.length + 1) }),
  field('Series', 'series', book.series),
  field('Number in series', 'series_index', book.series_index, 'input', { inputmode: 'decimal' }),
  field('Tags (comma separated)', 'tags', book.tags.join(', ')),
  field('Publisher', 'publisher', book.publisher),
  field('Language', 'language', book.language),
  field('Description', 'description', book.description, 'textarea'),
  h('div', { class: 'actions' },
    h('button', { class: 'primary', type: 'submit' }, 'Save'),
    h('button', { type: 'button', onclick: () => showDetails(book.id) }, 'Cancel')))
  $('#details-body').replaceChildren(h('h2', {}, 'Edit details'), form)
}

async function removeBook(book) {
  if (!(await api.confirm(`Remove "${book.title}" and delete its file from the library folder?`, 'Remove book'))) return
  await api.deleteBook(book.id)
  closeDetails()
  toast('Removed')
  refresh()
}

function closeDetails() {
  $('#details').hidden = true
  state.selected = null
}

async function importFiles() {
  try {
    await doImportFiles()
  } catch (e) {
    $('#import-status').hidden = true
    toast(`Import failed: ${e}`)
  }
}

async function doImportFiles() {
  // Android's picker filters by MIME type and knows none for fb2, azw3, ...,
  // so an extension filter would hide those books; let Rust sniff the format.
  const picked = await api.pickFiles(isAndroid ? [] : state.extensions)
  if (!picked) return
  const paths = Array.isArray(picked) ? picked : [picked]
  // Android returns content:// URIs that Rust can't open directly.
  const content = paths.filter(p => p.startsWith('content://'))
  const plain = paths.filter(p => !p.startsWith('content://'))
  const results = plain.length ? await api.importPaths(plain) : []
  for (const [i, uri] of content.entries()) {
    $('#import-status').hidden = false
    $('#import-status').textContent = `Importing ${i + 1} of ${content.length}`
    try {
      // Document ids are often encoded paths ("primary%3ABooks%2Fx.epub"): decode first.
      let last = uri.split('/').pop()
      try { last = decodeURIComponent(last) } catch {}
      const name = last.split(/[/:]/).pop() || 'book'
      results.push(await api.importUri(uri, name))
    } catch (e) {
      results.push({ status: 'failed', path: uri, error: String(e) })
    }
  }
  $('#import-status').hidden = true
  report(results)
}

async function importFolder() {
  try {
    const dir = await api.pickFolder()
    if (dir) report(await api.importPaths([dir]))
  } catch (e) {
    toast(`Import failed: ${e}`)
  }
}

function report(results) {
  const added = results.filter(r => r.status === 'added').length
  const dup = results.filter(r => r.status === 'duplicate').length
  const failed = results.filter(r => r.status === 'failed')
  const parts = [`Added ${added} book${added === 1 ? '' : 's'}`]
  if (dup) parts.push(`${dup} already in library`)
  if (failed.length) {
    parts.push(`${failed.length} failed`)
    console.warn('Import failures', failed)
  }
  toast(parts.join(' · '), failed.length ? 6000 : 3500)
  refresh()
}
