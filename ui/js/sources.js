// Find books: browse and search catalogs (built-in sources, OPDS catalogs
// and installed source extensions, including web page sources), then add books to the library.
import { api } from './api.js'
import { $, $$, h, toast } from './util.js'

const st = {
  sources: [],
  current: null, // SourceInfo
  history: [], // stack of { kind: 'browse'|'search', url, query }
  page: null, // current Feed
  busy: false,
}
let onImported = () => {}

export async function initSources(opts) {
  onImported = opts.onImported
  document.addEventListener('shelf-selected', hideSources)
  await loadSources()
}

async function loadSources() {
  try {
    st.sources = await api.sources()
  } catch (e) {
    st.sources = []
    console.warn('sources', e)
  }
  renderSidebar()
}

function renderSidebar() {
  const nav = $('#source-shelves')
  nav.replaceChildren(
    ...st.sources.map(s => h('button', {
      class: `shelf${st.current?.id === s.id ? ' active' : ''}`,
      'data-source': s.id,
      onclick: () => openSource(s.id),
    }, h('span', {}, s.name))),
    h('button', { class: 'shelf add-source', onclick: showAddSource }, h('span', {}, 'Add a source')),
  )
}

function showView() {
  $('#library-scroll').hidden = true
  $('#sources-view').hidden = false
  // Search, sort, Select and layout act on the library, so put them away here.
  $('#library-main').classList.add('sources-open')
  document.dispatchEvent(new CustomEvent('sources-shown'))
  $$('#shelves .shelf, #user-shelves .shelf, #format-shelves .shelf, #tag-shelves .shelf').forEach(b => b.classList.remove('active'))
  $('#sidebar').classList.remove('open')
}

function hideSources() {
  st.current = null
  $('#sources-view').hidden = true
  $('#library-scroll').hidden = false
  $('#library-main').classList.remove('sources-open')
  renderSidebar()
}

async function openSource(id) {
  st.current = st.sources.find(s => s.id === id)
  st.history = []
  st.page = null
  showView()
  renderSidebar()
  render()
  if (!st.current.missing.length) await go({ kind: 'browse', url: null })
}

async function go(step, push = true) {
  const src = st.current
  if (!src) return
  st.busy = true
  render()
  try {
    const feed = step.kind === 'search'
      ? await api.sourceSearch(src.id, step.query)
      : await api.sourceBrowse(src.id, step.url)
    if (st.current !== src) return
    if (push) st.history.push(step)
    st.page = feed
  } catch (e) {
    toast(String(e), 6000)
  } finally {
    st.busy = false
    if (st.current === src) render()
  }
}

function back() {
  if (st.history.length < 2) return
  st.history.pop()
  go(st.history[st.history.length - 1], false)
}

function render() {
  const src = st.current
  const view = $('#sources-view')
  if (!src) return
  const head = h('div', { class: 'src-head' },
    h('div', {},
      h('h1', {}, src.name),
      src.description ? h('p', { class: 'src-desc' }, src.description) : null),
    h('div', { class: 'src-actions' },
      src.settings.length ? h('button', { onclick: () => showSettings(src) }, 'Settings') : null,
      src.builtin ? null : h('button', { class: 'danger', onclick: () => removeSource(src) }, 'Remove')))

  if (src.missing.length) {
    view.replaceChildren(head, h('div', { class: 'src-empty' },
      h('p', {}, `This source needs ${src.missing.join(', ')} before it can be used.`),
      src.settings.find(f => f.help)?.help ? h('p', { class: 'muted' }, src.settings.find(f => f.help).help) : null,
      h('button', { class: 'primary', onclick: () => showSettings(src) }, 'Open settings')))
    return
  }

  const input = h('input', { type: 'search', placeholder: `Search ${src.name}`, value: currentQuery() })
  const form = h('form', {
    class: 'src-search',
    onsubmit: e => {
      e.preventDefault()
      const q = input.value.trim()
      if (q) go({ kind: 'search', query: q })
    },
  }, input, h('button', { class: 'primary', type: 'submit' }, 'Search'))

  const nav = h('div', { class: 'src-nav' },
    st.history.length > 1 ? h('button', { onclick: back }, 'Back') : null,
    h('span', { class: 'src-crumb' }, st.page?.title || ''),
    st.history.length > 1 ? h('button', { class: 'link', onclick: () => { st.history = []; go({ kind: 'browse', url: null }) } }, src.browsable ? 'Catalog home' : 'Start over') : null)

  const list = h('div', { class: 'src-results' })
  if (st.busy && !st.page) list.append(h('p', { class: 'muted' }, 'Loading…'))
  const entries = st.page?.entries ?? []
  const groups = st.page?.groups ?? []
  for (const entry of entries) if (entry.group == null) list.append(entryRow(entry))
  // OPDS 2 catalogs can split a page into titled groups.
  groups.forEach((g, i) => {
    const items = entries.filter(e => e.group === i)
    list.append(h('div', { class: 'src-group' },
      h('h2', {}, g.title || 'Untitled', g.count != null ? h('span', { class: 'muted' }, ` · ${g.count}`) : null),
      g.more ? h('button', { class: 'link', onclick: () => go({ kind: 'browse', url: g.more }) }, 'See all') : null))
    for (const entry of items) list.append(entryRow(entry))
    if (!items.length && !g.more) list.append(h('p', { class: 'muted small' }, 'The catalog sent no items for this group.'))
  })
  if (st.page && !entries.length && !groups.length) {
    // A web source with only a search page has nothing to show until a search.
    const searchFirst = !src.browsable && st.history.length <= 1 && !currentQuery()
    list.append(h('p', { class: 'muted' }, searchFirst ? `Search ${src.name} to find books.` : 'Nothing here.'))
  }

  const pager = h('div', { class: 'src-pager' },
    st.page?.next ? h('button', { onclick: () => go({ kind: 'browse', url: st.page.next }) }, 'Next page') : null)

  view.replaceChildren(head, form, nav, list, pager)
  view.classList.toggle('busy', st.busy)
}

function currentQuery() {
  const last = st.history[st.history.length - 1]
  return last?.kind === 'search' ? last.query : ''
}

// Thumbnails are fetched by the app's native client (which applies the
// source's network rules) and shown as data: URLs, a few at a time.
const thumbQueue = []
let thumbsActive = 0
function loadThumb(box, url) {
  const sourceId = st.current?.id
  thumbQueue.push(async () => {
    if (!box.isConnected || st.current?.id !== sourceId) return
    try {
      const src = await api.sourceThumbnail(sourceId, url)
      if (box.isConnected) box.append(h('img', { src, alt: '' }))
    } catch { /* no thumbnail */ }
  })
  // Rows are attached to the page after they're built; start on the next tick.
  setTimeout(pumpThumbs)
}
function pumpThumbs() {
  while (thumbsActive < 4 && thumbQueue.length) {
    const job = thumbQueue.shift()
    thumbsActive++
    job().finally(() => { thumbsActive--; pumpThumbs() })
  }
}

function entryRow(entry) {
  const isNav = !entry.acquisitions.length && entry.navigation
  const thumb = h('div', { class: isNav ? 'src-thumb nav' : 'src-thumb' })
  if (entry.thumbnail) loadThumb(thumb, entry.thumbnail)
  const free = entry.acquisitions.filter(a => a.open)
  const best = free.find(a => a.format) ?? null
  const action = best
    ? h('button', { class: 'primary', onclick: e => addBook(entry, best, e.currentTarget) }, `Add ${formatLabel(best, free)}`)
    : entry.navigation
      ? h('button', { onclick: () => go({ kind: 'browse', url: entry.navigation }) }, entry.acquisitions.length ? 'Details' : 'Open')
      : entry.acquisitions.length
        ? h('span', { class: 'muted small' }, free.length ? 'Format not supported' : 'Not a free download')
        : null
  const others = free.filter(a => a.format && a !== best)
  return h('div', { class: 'src-row' },
    thumb,
    h('div', { class: 'src-meta' },
      h('div', { class: 'title' }, entry.title || 'Untitled'),
      entry.authors.length ? h('div', { class: 'author' }, entry.authors.join(', ')) : null,
      entry.summary ? h('p', { class: 'summary' }, entry.summary) : null,
      others.length ? h('div', { class: 'alt-formats' }, 'Also: ', ...others.map((a, i) => [
        i ? ', ' : '',
        h('button', { class: 'link', onclick: e => addBook(entry, a, e.currentTarget) }, formatLabel(a, free)),
      ])) : null),
    h('div', { class: 'src-action' }, action))
}

// Audiobooks come as one M4B, a zip of MP3s, or a single file. A long book's
// M4B can be split into parts, which are numbered so they can be told apart.
function formatLabel(acq, all) {
  if (acq.format !== 'audio') return acq.format.toUpperCase()
  if (acq.mime === 'application/zip') return 'MP3 zip'
  if (acq.mime !== 'audio/mp4') return 'MP3'
  const parts = all.filter(a => a.mime === 'audio/mp4')
  return parts.length > 1 ? `M4B part ${parts.indexOf(acq) + 1}` : 'M4B'
}

async function addBook(entry, acq, btn) {
  const label = btn.textContent
  btn.disabled = true
  btn.textContent = 'Adding…'
  try {
    const r = await api.sourceDownload(st.current.id, acq.url, entry.title, acq.mime)
    if (r.status === 'added') {
      btn.textContent = 'Added'
      toast(`Added “${r.book.title}” to your library`)
      onImported()
    } else if (r.status === 'duplicate') {
      btn.textContent = 'In library'
      toast('That book is already in your library')
    } else {
      throw new Error(r.error)
    }
  } catch (e) {
    btn.disabled = false
    btn.textContent = label
    toast(`Couldn't add the book: ${e.message ?? e}`, 6000)
  }
}

// ---------- Settings, add and remove (shown in the side panel) ----------

function panel(...children) {
  $('#details-body').replaceChildren(...children.filter(Boolean))
  $('#details').hidden = false
}

function showSettings(src) {
  const inputs = {}
  const form = h('form', {
    onsubmit: async e => {
      e.preventDefault()
      const values = {}
      for (const f of src.settings) {
        const v = inputs[f.key].value
        // Untouched password fields keep their saved value.
        values[f.key] = f.type === 'password' && v === '' && src.has_value[f.key] ? null : v
      }
      try {
        const info = await api.sourceSaveSettings(src.id, values)
        toast('Settings saved')
        $('#details').hidden = true
        await loadSources()
        if (st.current?.id === info.id) openSource(info.id)
      } catch (err) {
        toast(String(err), 6000)
      }
    },
  },
  ...src.settings.map(f => {
    const input = h('input', {
      name: f.key,
      type: f.type === 'password' ? 'password' : f.type === 'url' ? 'url' : 'text',
      value: src.values[f.key] ?? '',
      placeholder: f.type === 'password' && src.has_value[f.key] ? 'Saved. Type to replace it.' : '',
      autocomplete: 'off',
      required: f.required,
    })
    inputs[f.key] = input
    return h('label', {}, f.label, input, f.help ? h('small', {}, f.help) : null)
  }),
  h('div', { class: 'actions' },
    h('button', { class: 'primary', type: 'submit' }, 'Save settings'),
    h('button', { type: 'button', onclick: () => ($('#details').hidden = true) }, 'Cancel')))
  panel(h('h2', {}, `${src.name} settings`), form,
    h('p', { class: 'muted small' }, 'Settings are stored on this device, in the app’s data folder.'))
}

function showAddSource() {
  const f = {}
  const field = (label, name, type = 'text', placeholder = '') => {
    f[name] = h('input', { name, type, placeholder, autocomplete: 'off' })
    return h('label', {}, label, f[name])
  }
  const catalogForm = h('form', {
    onsubmit: async e => {
      e.preventDefault()
      try {
        const info = await api.sourceAddCatalog(f.name.value, f.url.value, f.user.value, f.pass.value)
        toast(`Added ${info.name}`)
        $('#details').hidden = true
        await loadSources()
        openSource(info.id)
      } catch (err) {
        toast(String(err), 6000)
      }
    },
  },
  field('Name', 'name', 'text', 'My Calibre library'),
  field('Catalog address', 'url', 'url', 'https://example.org/opds'),
  field('Username (if needed)', 'user'),
  field('Password (if needed)', 'pass', 'password'),
  h('div', { class: 'actions' }, h('button', { class: 'primary', type: 'submit' }, 'Add catalog')))

  panel(
    h('h2', {}, 'Add a source'),
    h('p', { class: 'muted' }, 'Any OPDS catalog works: a Calibre content server, Kavita, Komga, a public library feed and more.'),
    catalogForm,
    h('h3', { class: 'panel-sub' }, 'Install an extension'),
    h('p', { class: 'muted' }, 'An extension is a small JSON file that describes a catalog, or a website with a search page, and the settings it needs. Only install extensions from people you trust, and only use sources you have the right to download from.'),
    h('button', { onclick: installExtension }, 'Choose extension file…'),
  )
}

async function installExtension() {
  try {
    const picked = await api.pickManifest()
    if (!picked) return
    const path = Array.isArray(picked) ? picked[0] : picked
    const info = await api.sourceInstall(path)
    toast(`Installed ${info.name}`)
    $('#details').hidden = true
    await loadSources()
    openSource(info.id)
  } catch (e) {
    toast(String(e), 6000)
  }
}

async function removeSource(src) {
  if (!(await api.confirm(`Remove ${src.name} and its saved settings? Books you added from it stay in your library.`, 'Remove source'))) return
  try {
    await api.sourceRemove(src.id)
    toast(`Removed ${src.name}`)
    await loadSources()
    hideSources()
  } catch (e) {
    toast(String(e), 6000)
  }
}

