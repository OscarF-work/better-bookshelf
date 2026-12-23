import { api, isAndroid, isMobile } from './api.js'
import { $, $$, h, toast, debounce, pct, prefs, span } from './util.js'
import { menu, popover, closeMenu, menuOpen, icon, promptText, onLongPress, lastPointer, closeButton } from './menu.js'
import { settingsOpen } from './settings.js'
import { coverEl, isAudio, inProgress, nearEnd, leftLabel, openLabel, readVerb } from './books.js'
import { releaseAudio, audioLibraryChanged } from './player.js'

const FORMAT_LABELS = {
  epub: 'EPUB', pdf: 'PDF', mobi: 'MOBI', azw3: 'AZW3', fb2: 'FB2', fbz: 'FB2 (zip)',
  cbz: 'Comics (CBZ)', cbr: 'Comics (CBR)', txt: 'Text', audio: 'Audiobooks',
}

// Shelf colours: light enough to read on the cloth sidebar and on paper.
const SHELF_COLORS = [
  ['Brass', '#c9a063'], ['Sage', '#8fb3a0'], ['Sky', '#7fa6c9'], ['Rose', '#d08a86'],
  ['Lavender', '#a99ac8'], ['Ochre', '#d1b04f'], ['Teal', '#6fb7b4'], ['Stone', '#b7b2a6'],
]

const state = {
  shelf: 'home', // 'home' | 'all' | 'reading' | 'series' | 'finished' | 'hidden' | 'shelf:3' | 'format:epub' | 'tag:x'
  series: null, // key of the series opened inside the current view, or null
  groupSeries: prefs.get('groupSeries', true),
  collapsed: new Set(prefs.get('collapsedShelves', [])), // shelf ids whose sub-shelves are folded away
  search: '',
  sort: prefs.get('sort', 'recently_added'),
  layout: prefs.get('layout', 'grid'),
  books: [],
  all: [], // every book, hidden too: for series and sub-shelf covers
  shelves: [], // depth-first: each shelf followed by its sub-shelves
  items: [], // what the grid shows: { book } | { series, books } | { shelf }
  counts: { finished: 0, hidden: 0 },
  selected: null, // the book in the details panel
  extensions: [],
  audioExtensions: [],
  // Multi-select
  sel: new Set(),
  selecting: false,
  sticky: false, // entered with the Select button: stays on with nothing picked
  anchor: null, // last clicked id, for Shift-click ranges
  pickFor: null, // shelf id when choosing books to add to it
}

let onOpenBook = () => {}

const byId = id => state.books.find(b => b.id === id)
const shelfById = id => state.shelves.find(s => s.id === id)
const currentShelfId = () => state.shelf.startsWith('shelf:') ? Number(state.shelf.slice(6)) : null
const plural = (n, word = 'book') => `${n} ${word}${n === 1 ? '' : 's'}`

/* Series: books whose metadata names the same series (ignoring case and
   extra spaces) group into one stack, in reading order. */
const seriesKey = name => (name ?? '').trim().replace(/\s+/g, ' ').toLowerCase()
const byIndex = (a, b) => (a.series_index ?? Infinity) - (b.series_index ?? Infinity) || a.title.localeCompare(b.title)
const seriesNum = i => i == null ? '' : String(Math.round(i * 100) / 100)
/** The name as most of its books spell it. */
function seriesName(books) {
  const n = new Map()
  for (const b of books) if (b.series) n.set(b.series.trim(), (n.get(b.series.trim()) ?? 0) + 1)
  return [...n].sort((a, b) => b[1] - a[1])[0]?.[0] ?? ''
}
const seriesBooks = (key, from = state.books) => from.filter(b => seriesKey(b.series) === key).sort(byIndex)
/** The book to read next: one you're partway through, else the first unfinished. */
const nextInSeries = books => books.find(b => !b.finished_at && (b.progress?.fraction ?? 0) > 0)
  ?? books.find(b => !b.finished_at) ?? null

/* Sub-shelves */
const childrenOf = id => state.shelves.filter(s => (s.parent_id ?? null) === id)
function descendantsOf(id) {
  const out = []
  const walk = p => childrenOf(p).forEach(s => { out.push(s); walk(s.id) })
  walk(id)
  return out
}
function shelfPath(id) {
  const out = []
  for (let s = shelfById(id); s && out.length < 64; s = s.parent_id != null ? shelfById(s.parent_id) : null) out.unshift(s)
  return out
}
const pathLabel = id => shelfPath(id).map(s => s.name).join(' › ')
/** Book ids in the order the grid shows them (stacks expanded). */
const displayIds = () => state.items.flatMap(i => i.book ? [i.book.id] : i.books ? i.books.map(b => b.id) : [])
const editing = e => e.target.closest?.('input, textarea, select, [contenteditable]')
/** The dashboard is showing (Home, not searching or choosing books). */
const onHome = () => state.shelf === 'home' && !state.search && state.pickFor == null && state.series == null

export async function initLibrary({ openBook }) {
  onOpenBook = openBook
  const info = await api.info()
  state.extensions = info.extensions
  state.audioExtensions = info.audio_extensions ?? []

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
  $('#select-mode').onclick = () => (state.selecting ? clearSelection() : startSelecting())
  $('#group-series').onclick = () => setGroupSeries(!state.groupSeries)
  syncGroupButton()
  $('#import-files').onclick = importFiles
  $('#empty-import').onclick = importFiles
  // The folder picker is not supported on Android/iOS.
  $('#import-folder').hidden = isMobile
  $('#import-folder').onclick = importFolder
  $('#details-close').onclick = closeDetails
  $('#menu-btn').onclick = () => $('#sidebar').classList.toggle('open')
  wireSidebarClose()
  $('#shelves').addEventListener('click', e => {
    const b = e.target.closest('[data-shelf]')
    if (b) selectShelf(b.dataset.shelf)
  })
  $('#new-shelf').onclick = () => newShelfInline()

  wireBooks()
  wireMarquee()
  wireUserShelves()
  document.addEventListener('keydown', onKey)
  document.addEventListener('sources-shown', () => {
    state.pickFor = null
    clearSelection({ quiet: true })
    syncSelection()
  })

  api.onImportProgress(({ done, total, title, fraction }) => {
    const el = $('#import-status')
    el.hidden = done >= total
    el.textContent = `Importing ${done} of ${total}${title ? `: ${title}` : ''}${fraction ? ` (${pct(fraction)})` : ''}`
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
  clearSelection()
  await onOpenBook(fresh)
}

function setLayout(layout) {
  state.layout = layout
  prefs.set('layout', layout)
  $('#books').className = layout
  $('#layout-grid').classList.toggle('active', layout === 'grid')
  $('#layout-list').classList.toggle('active', layout === 'list')
}

function syncGroupButton() {
  const b = $('#group-series')
  b.classList.toggle('active', state.groupSeries)
  b.setAttribute('aria-pressed', String(state.groupSeries))
  b.title = state.groupSeries ? 'Series are grouped into stacks. Click to show every book.' : 'Group books in a series into one stack'
}

function setGroupSeries(on) {
  state.groupSeries = on
  prefs.set('groupSeries', on)
  syncGroupButton()
  renderBooks()
  syncSelection()
  toast(on ? 'Books in a series are stacked together. Open a stack to see them in order.' : 'Showing every book on its own', 3000)
}

function selectShelf(shelf, { keepPick = false, series = null } = {}) {
  document.dispatchEvent(new CustomEvent('shelf-selected'))
  if (!keepPick) {
    state.pickFor = null
    clearSelection({ quiet: true })
  }
  state.shelf = shelf
  state.series = series
  // Unfold the sidebar down to a sub-shelf you open.
  if (shelf.startsWith('shelf:')) {
    for (const s of shelfPath(Number(shelf.slice(6))).slice(0, -1)) state.collapsed.delete(s.id)
    saveCollapsed()
  }
  $('#sidebar').classList.remove('open')
  $('#library-scroll').scrollTop = 0
  refresh()
}

function currentQuery() {
  const q = { search: state.search || null, sort: state.sort, format: null, tag: null }
  if (state.shelf === 'reading') q.sort = 'recently_opened'
  if (state.shelf === 'finished') q.finished = true
  if (state.shelf === 'hidden') q.visibility = 'hidden'
  if (state.shelf.startsWith('shelf:')) {
    q.shelf = currentShelfId()
    // Searching a shelf looks inside its sub-shelves too.
    q.shelf_deep = !!state.search
  }
  if (state.shelf.startsWith('format:')) q.format = state.shelf.slice(7)
  if (state.shelf.startsWith('tag:')) q.tag = state.shelf.slice(4)
  return q
}

let refreshing = null
let again = false
/** Reload books and the sidebar. Overlapping calls collapse into one more. */
export async function refresh() {
  if (refreshing) {
    again = true
    return refreshing
  }
  refreshing = (async () => {
    do {
      again = false
      await load()
    } while (again)
  })()
  try {
    await refreshing
  } finally {
    refreshing = null
  }
}

async function load() {
  try {
    const [books, shelves, all] = await Promise.all([
      api.listBooks(currentQuery()),
      api.shelves(),
      api.listBooks({ visibility: 'all' }),
    ])
    let list = books
    if (state.shelf === 'reading') list = list.filter(b => b.last_opened_at && !b.finished_at && !nearEnd(b, 0.99))
    state.books = list
    state.all = all
    audioLibraryChanged(all)
    state.shelves = shelves
    // A shelf deleted elsewhere: fall back to all books.
    if (currentShelfId() != null && !shelfById(currentShelfId())) {
      state.shelf = 'all'
      state.series = null
      return load()
    }
    // The series you had open has gone from this view (renamed, emptied).
    if (state.series != null && !list.some(b => seriesKey(b.series) === state.series)) state.series = null
    // Selection only ever holds books you can see.
    const visible = new Set(list.map(b => b.id))
    for (const id of state.sel) if (!visible.has(id)) state.sel.delete(id)
    if (state.selecting && !state.sel.size && !state.sticky) state.selecting = false
    renderBooks()
    await renderSidebar(all)
    syncSelection()
  } catch (e) {
    toast(`Could not load library: ${e}`)
  }
}

/* ---------- Sidebar ---------- */

async function renderSidebar(all) {
  const shown = all.filter(b => !b.hidden)
  state.counts.hidden = all.length - shown.length
  state.counts.finished = shown.filter(b => b.finished_at).length

  $$('#shelves .shelf').forEach(b => b.classList.toggle('active', b.dataset.shelf === state.shelf))
  const fin = $('#shelves [data-shelf="finished"]')
  fin.hidden = !state.counts.finished && state.shelf !== 'finished'
  fin.querySelector('.count').textContent = state.counts.finished || ''
  const nSeries = new Set(shown.map(b => seriesKey(b.series)).filter(Boolean)).size
  const ser = $('#shelves [data-shelf="series"]')
  ser.hidden = !nSeries && state.shelf !== 'series'
  ser.querySelector('.count').textContent = nSeries || ''
  const hid = $('#shelves [data-shelf="hidden"]')
  hid.hidden = !state.counts.hidden && state.shelf !== 'hidden'
  hid.querySelector('.count').textContent = state.counts.hidden || ''

  renderUserShelves()

  const counts = {}
  for (const b of shown) counts[b.format] = (counts[b.format] ?? 0) + 1
  $('#format-shelves').replaceChildren(...Object.keys(FORMAT_LABELS).filter(f => counts[f]).map(f =>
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

const spine = color => h('span', { class: `spine${color ? '' : ' plain'}`, style: color ? { '--c': color } : null, 'aria-hidden': 'true' })

function saveCollapsed() {
  prefs.set('collapsedShelves', [...state.collapsed].filter(id => shelfById(id) || !state.shelves.length))
}

/** Is this shelf tucked inside a folded-away parent? */
function folded(s) {
  for (let p = s.parent_id != null ? shelfById(s.parent_id) : null; p; p = p.parent_id != null ? shelfById(p.parent_id) : null) {
    if (state.collapsed.has(p.id)) return true
  }
  return false
}

function chevron() {
  const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg')
  svg.setAttribute('viewBox', '0 0 20 20')
  svg.setAttribute('aria-hidden', 'true')
  const p = document.createElementNS('http://www.w3.org/2000/svg', 'path')
  p.setAttribute('d', 'm7.5 5.5 5 4.5-5 4.5')
  svg.append(p)
  return svg
}

function renderUserShelves() {
  const nav = $('#user-shelves')
  if (nav.querySelector('.shelf-input')) return // don't yank a field from under the user
  const nested = state.shelves.some(s => s.parent_id != null)
  nav.classList.toggle('nested', nested)
  nav.replaceChildren(...state.shelves.filter(s => !folded(s)).map(s => {
    const kids = childrenOf(s.id).length
    const open = !state.collapsed.has(s.id)
    return h('button', {
      class: `shelf user-shelf${state.shelf === `shelf:${s.id}` ? ' active' : ''}${kids ? ' has-kids' : ''}`,
      'data-shelf': `shelf:${s.id}`,
      'data-drop': `shelf:${s.id}`,
      'data-id': s.id,
      'aria-expanded': kids ? String(open) : null,
      style: { '--depth': s.depth ?? 0 },
      title: pathLabel(s.id),
    },
    h('span', { class: 'shelf-name' },
      nested ? h('span', {
        class: `twisty${kids ? '' : ' none'}`,
        role: kids ? 'button' : null,
        'aria-label': kids ? `${open ? 'Fold away' : 'Show'} the shelves in ${s.name}` : null,
        title: kids ? (open ? 'Fold away sub-shelves' : `Show ${plural(kids, 'sub-shelf').replace('shelfs', 'shelves')}`) : null,
      }, kids ? chevron() : null) : null,
      spine(s.color), h('span', { class: 'label' }, s.name)),
    h('span', { class: 'count', title: s.total !== s.count ? `${plural(s.total)} here and in its sub-shelves` : null }, s.total || ''),
    h('span', { class: 'shelf-more', role: 'button', 'aria-label': `${s.name} options`, title: 'Options' }, icon('more')))
  }))
  if (!state.shelves.length) {
    nav.append(h('button', { class: 'shelf ghost-shelf', 'data-drop': 'new', onclick: () => newShelfInline() },
      h('span', { class: 'shelf-name' }, spine(null), h('span', {}, 'Make a shelf'))))
  }
  nav.append(h('div', { class: 'shelf drop-new', 'data-drop': 'new', 'aria-hidden': 'true' },
    h('span', { class: 'shelf-name' }, icon('plus'), h('span', {}, 'New shelf with these'))))
}

function toggleFold(id, open = state.collapsed.has(id)) {
  if (open) state.collapsed.delete(id)
  else state.collapsed.add(id)
  saveCollapsed()
  renderUserShelves()
  $(`#user-shelves .user-shelf[data-id="${id}"]`)?.focus({ preventScroll: true })
}

function wireUserShelves() {
  const nav = $('#user-shelves')
  nav.addEventListener('click', e => {
    if (suppressClick) return
    const row = e.target.closest('.user-shelf')
    if (!row) return
    if (e.target.closest('.shelf-more')) {
      e.stopPropagation()
      shelfMenu(Number(row.dataset.id), { at: e.target.closest('.shelf-more') })
      return
    }
    if (e.target.closest('.twisty:not(.none)')) {
      e.stopPropagation()
      toggleFold(Number(row.dataset.id))
      return
    }
    selectShelf(row.dataset.shelf)
  })
  // Left and right fold and unfold a shelf's sub-shelves, as in a file tree.
  nav.addEventListener('keydown', e => {
    const row = e.target.closest('.user-shelf.has-kids')
    if (!row || (e.key !== 'ArrowLeft' && e.key !== 'ArrowRight')) return
    e.preventDefault()
    toggleFold(Number(row.dataset.id), e.key === 'ArrowRight')
  })
  nav.addEventListener('dblclick', e => {
    const row = e.target.closest('.user-shelf')
    if (row && !e.target.closest('.shelf-more, .twisty')) renameShelfInline(Number(row.dataset.id))
  })
  nav.addEventListener('contextmenu', e => {
    const row = e.target.closest('.user-shelf')
    if (!row) return
    e.preventDefault()
    shelfMenu(Number(row.dataset.id), { at: { x: e.clientX, y: e.clientY } })
  })
  onLongPress(nav, e => {
    const row = e.target.closest('.user-shelf')
    if (row) shelfMenu(Number(row.dataset.id), { at: row })
  })
  wireShelfReorder(nav)
}

function shelfMenu(id, { at } = {}) {
  const s = shelfById(id)
  if (!s) return
  const kids = childrenOf(id).length
  menu([
    { label: 'Open', icon: 'open', run: () => selectShelf(`shelf:${id}`) },
    { label: 'Add books…', icon: 'plus', run: () => pickBooksFor(id) },
    { label: 'New shelf inside…', icon: 'folder', run: () => newShelfInline({ parent: id }) },
    '-',
    { label: 'Rename', icon: 'rename', run: () => renameShelfInline(id) },
    { label: 'Move to…', icon: 'move', run: () => moveShelfMenu(id, { at }) },
    kids && !state.collapsed.has(id) ? { label: 'Fold away its shelves', icon: 'up', run: () => toggleFold(id, false) } : null,
    kids && state.collapsed.has(id) ? { label: 'Show its shelves', icon: 'down', run: () => toggleFold(id, true) } : null,
    '-',
    { swatches: [['No colour', null], ...SHELF_COLORS], current: s.color ?? null, label: 'Shelf colour', run: c => setShelfColor(id, c) },
    '-',
    { label: 'Delete shelf…', icon: 'trash', danger: true, run: () => deleteShelf(id) },
  ], { at, title: pathLabel(id) })
}

/** Pick where a shelf goes: the top level or inside another shelf. */
function moveShelfMenu(id, { at } = {}) {
  const s = shelfById(id)
  if (!s) return
  const inside = new Set([id, ...descendantsOf(id).map(x => x.id)])
  const places = state.shelves.filter(x => !inside.has(x.id))
  menu([
    { label: 'Top level', icon: 'shelf', disabled: s.parent_id == null, hint: s.parent_id == null ? 'Here now' : '', run: () => placeShelf(id, null, null) },
    places.length ? '-' : null,
    ...places.map(x => ({
      label: x.name,
      indent: x.depth,
      icon: x.depth ? null : 'folder',
      disabled: x.id === s.parent_id,
      hint: x.id === s.parent_id ? 'Here now' : '',
      run: () => placeShelf(id, x.id, null),
    })),
  ], { at, title: `Move “${s.name}” to…` })
}

/**
 * Put a shelf (and its sub-shelves) inside `parent` before `before`, with
 * Undo when it changed parent.
 */
async function placeShelf(id, parent, before) {
  const s = shelfById(id)
  if (!s) return
  const oldParent = s.parent_id ?? null
  const sibs = childrenOf(oldParent)
  const oldBefore = sibs[sibs.findIndex(x => x.id === id) + 1]?.id ?? null
  try {
    state.shelves = await api.shelfPlace(id, parent, before)
  } catch (e) {
    toast(String(e))
    return
  }
  if (parent != null) {
    state.collapsed.delete(parent)
    saveCollapsed()
  }
  renderUserShelves()
  refresh()
  if (oldParent !== parent) {
    toast(parent == null ? `Moved “${s.name}” to the top level` : `Moved “${s.name}” into ${shelfById(parent)?.name ?? 'the shelf'}`, 4000, {
      label: 'Undo',
      run: async () => {
        try {
          state.shelves = await api.shelfPlace(id, oldParent, oldBefore)
        } catch (e) {
          toast(String(e))
        }
        refresh()
      },
    })
  }
}

function nextColor() {
  const used = new Set(state.shelves.map(s => s.color))
  return (SHELF_COLORS.find(([, c]) => !used.has(c)) ?? SHELF_COLORS[state.shelves.length % SHELF_COLORS.length])[1]
}

/** Type a name straight into the sidebar. Resolves to the new shelf or null. */
function newShelfInline({ bookIds = [], parent = null } = {}) {
  const nav = $('#user-shelves')
  if (matchMedia('(max-width: 760px)').matches && !$('#sidebar').classList.contains('open')) {
    return newShelfDialog({ bookIds, parent })
  }
  if (parent != null && state.collapsed.has(parent)) {
    state.collapsed.delete(parent)
    saveCollapsed()
    renderUserShelves()
  }
  return new Promise(resolve => {
    const color = parent != null ? (shelfById(parent)?.color ?? nextColor()) : nextColor()
    nav.querySelector('.ghost-shelf')?.remove()
    const inParent = parent != null ? shelfById(parent) : null
    const input = h('input', { class: 'shelf-input', type: 'text', placeholder: inParent ? `Shelf in ${inParent.name}` : 'Shelf name', maxlength: 80, 'aria-label': inParent ? `New shelf in ${inParent.name}` : 'New shelf name' })
    const row = h('div', { class: 'shelf editing', style: { '--depth': inParent ? inParent.depth + 1 : 0 } }, h('span', { class: 'shelf-name' }, spine(color), input))
    // Under its parent's last sub-shelf, or at the end of the list.
    const last = inParent ? [inParent, ...descendantsOf(parent)].at(-1) : null
    const after = last ? nav.querySelector(`.user-shelf[data-id="${last.id}"]`) : null
    if (after) after.after(row)
    else nav.querySelector('.drop-new').before(row)
    row.scrollIntoView({ block: 'nearest' })
    input.focus()
    let done = false
    // `blurred`: focus already moved elsewhere, so on an error give up rather
    // than pulling focus back into the field again and again.
    const finish = async (commit, blurred = false) => {
      if (done) return
      const name = input.value.trim()
      if (commit && name) {
        try {
          const shelf = await api.shelfCreate(name, color, parent)
          done = true
          row.remove()
          if (bookIds.length) await api.shelfAdd(shelf.id, bookIds)
          await refresh()
          toast(bookIds.length ? `Made “${shelf.name}” with ${plural(bookIds.length)}`
            : inParent ? `Made “${shelf.name}” in ${inParent.name}`
              : `Made “${shelf.name}”. Drag books onto it, or select books and choose Add to shelf.`, bookIds.length || inParent ? 3500 : 5000)
          resolve(shelf)
        } catch (e) {
          toast(String(e))
          if (!blurred) { input.focus(); return }
        }
        if (done) return
      }
      done = true
      row.remove()
      renderUserShelves()
      resolve(null)
    }
    input.addEventListener('keydown', e => {
      if (e.key === 'Enter') { e.preventDefault(); finish(true) }
      if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); finish(false) }
    })
    input.addEventListener('blur', () => setTimeout(() => finish(!!input.value.trim(), true), 0))
  })
}

async function newShelfDialog({ bookIds = [], parent = null } = {}) {
  const taken = new Set(childrenOf(parent).map(s => s.name.toLowerCase()))
  const inParent = parent != null ? shelfById(parent) : null
  const name = await promptText({
    title: inParent ? `New shelf in ${inParent.name}` : 'New shelf',
    label: bookIds.length ? `Name a shelf for ${plural(bookIds.length)}` : 'Name',
    placeholder: 'School, Summer reads, Favourites…',
    ok: 'Make shelf',
    validate: v => taken.has(v.toLowerCase()) ? `There is already a shelf with that name${inParent ? ` in ${inParent.name}` : ''}.` : null,
  })
  if (!name) return null
  try {
    const shelf = await api.shelfCreate(name, inParent?.color ?? nextColor(), parent)
    if (bookIds.length) await api.shelfAdd(shelf.id, bookIds)
    await refresh()
    toast(bookIds.length ? `Made “${shelf.name}” with ${plural(bookIds.length)}` : `Made “${shelf.name}”`)
    return shelf
  } catch (e) {
    toast(String(e))
    return null
  }
}

function renameShelfInline(id) {
  const s = shelfById(id)
  const row = $(`#user-shelves .user-shelf[data-id="${id}"]`)
  if (!s) return
  if (!row || row.offsetParent === null) return renameShelfDialog(id)
  const input = h('input', { class: 'shelf-input', type: 'text', value: s.name, maxlength: 80, 'aria-label': 'Shelf name' })
  const edit = h('div', { class: 'shelf editing' }, h('span', { class: 'shelf-name' }, spine(s.color), input))
  row.replaceWith(edit)
  input.focus()
  input.select()
  let done = false
  const finish = async (commit, blurred = false) => {
    if (done) return
    const name = input.value.trim()
    if (commit && name && name !== s.name) {
      try {
        await api.shelfRename(id, name)
      } catch (e) {
        toast(String(e))
        // After a blur, keep the old name instead of pulling focus back.
        if (!blurred) { input.focus(); return }
      }
    }
    done = true
    edit.remove()
    await refresh()
    renderUserShelves()
  }
  input.addEventListener('keydown', e => {
    if (e.key === 'Enter') { e.preventDefault(); finish(true) }
    if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); finish(false) }
  })
  input.addEventListener('blur', () => setTimeout(() => finish(true, true), 0))
}

async function renameShelfDialog(id) {
  const s = shelfById(id)
  const name = await promptText({ title: 'Rename shelf', value: s.name, ok: 'Rename' })
  if (!name || name === s.name) return
  try {
    await api.shelfRename(id, name)
    refresh()
  } catch (e) {
    toast(String(e))
  }
}

async function setShelfColor(id, color) {
  try {
    await api.shelfSetColor(id, color)
    refresh()
  } catch (e) {
    toast(String(e))
  }
}

async function deleteShelf(id) {
  const s = shelfById(id)
  if (!s) return
  const kids = childrenOf(id)
  const up = s.parent_id != null ? `up into ${shelfById(s.parent_id)?.name ?? 'its parent'}` : 'up to the top level'
  const names = kids.length <= 3 ? kids.map(k => `“${k.name}”`).join(', ') : `${kids.length} shelves`
  const msg = [
    s.count ? `Delete the shelf “${s.name}”? Its ${plural(s.count)} stay in your library.` : kids.length ? `Delete the shelf “${s.name}”?` : `Delete the empty shelf “${s.name}”?`,
    kids.length ? `The ${kids.length === 1 ? 'shelf' : 'shelves'} inside it (${names}) move ${up}, with their books.` : '',
  ].filter(Boolean).join('\n\n')
  if (!(await api.confirm(msg, 'Delete shelf'))) return
  try {
    await api.shelfDelete(id)
    if (state.shelf === `shelf:${id}`) state.shelf = s.parent_id != null ? `shelf:${s.parent_id}` : 'all'
    toast(`Deleted “${s.name}”`)
    refresh()
  } catch (e) {
    toast(String(e))
  }
}

/**
 * Drag shelves in the sidebar (mouse): drop on the top or bottom edge of a
 * shelf to put it before or after, or on the middle to put it inside. A
 * folded shelf you hover over unfolds.
 */
function wireShelfReorder(nav) {
  nav.addEventListener('pointerdown', e => {
    const row = e.target.closest('.user-shelf')
    if (!row || e.button !== 0 || e.pointerType !== 'mouse' || e.target.closest('.shelf-more, .twisty')) return
    const id = Number(row.dataset.id)
    const sx = e.clientX, sy = e.clientY
    let dragging = false, target = null, zone = null, unfoldTimer = null
    const own = new Set([id, ...descendantsOf(id).map(x => x.id)])
    const rows = () => $$('#user-shelves .user-shelf')
    const clear = () => rows().forEach(r => r.classList.remove('insert-before', 'insert-after', 'nest-into', 'lifting'))
    const tip = h('div', { class: 'reorder-tip', hidden: true })
    const move = ev => {
      if (!dragging) {
        if (Math.hypot(ev.clientX - sx, ev.clientY - sy) < 5) return
        dragging = true
        document.body.classList.add('reordering')
        document.body.append(tip)
      }
      clear()
      for (const r of rows()) if (own.has(Number(r.dataset.id))) r.classList.add('lifting')
      target = null
      zone = null
      const list = rows().filter(r => !own.has(Number(r.dataset.id)))
      for (const r of list) {
        const b = r.getBoundingClientRect()
        if (ev.clientY >= b.top && ev.clientY < b.bottom) {
          target = r
          const f = (ev.clientY - b.top) / b.height
          zone = f < 0.28 ? 'before' : f > 0.72 ? 'after' : 'into'
        }
      }
      if (!target && list.length) {
        const first = list[0].getBoundingClientRect(), last = list.at(-1).getBoundingClientRect()
        if (ev.clientY < first.top) { target = list[0]; zone = 'before' }
        if (ev.clientY >= last.bottom && ev.clientY < last.bottom + 60) { target = list.at(-1); zone = 'after' }
      }
      const t = target && shelfById(Number(target.dataset.id))
      // "After" a shelf whose sub-shelves are showing means first inside it.
      if (t && zone === 'after' && childrenOf(t.id).some(x => x.id !== id) && !state.collapsed.has(t.id)) zone = 'first'
      if (target) target.classList.add(zone === 'into' ? 'nest-into' : zone === 'before' ? 'insert-before' : 'insert-after')
      const me = shelfById(id)
      tip.hidden = !t
      if (t) {
        tip.textContent = zone === 'into' || zone === 'first' ? `Put inside ${t.name}` : (t.parent_id ?? null) !== (me?.parent_id ?? null)
          ? `Move to ${t.parent_id != null ? shelfById(t.parent_id)?.name : 'the top level'}` : 'Move here'
        tip.style.transform = `translate(${ev.clientX + 14}px, ${ev.clientY + 12}px)`
      }
      clearTimeout(unfoldTimer)
      if (t && zone === 'into' && state.collapsed.has(t.id)) {
        unfoldTimer = setTimeout(() => {
          state.collapsed.delete(t.id)
          saveCollapsed()
          renderUserShelves()
        }, 650)
      }
    }
    const up = async () => {
      removeEventListener('pointermove', move)
      removeEventListener('pointerup', up)
      removeEventListener('keydown', key, true)
      clearTimeout(unfoldTimer)
      tip.remove()
      if (!dragging) return
      swallowNextClick()
      document.body.classList.remove('reordering')
      clear()
      const t = target && shelfById(Number(target.dataset.id))
      if (!t || !zone) return
      // On the middle: last inside it. Just under an open shelf: first inside it.
      if (zone === 'into') return placeShelf(id, t.id, null)
      if (zone === 'first') return placeShelf(id, t.id, childrenOf(t.id).find(x => x.id !== id)?.id ?? null)
      const parent = t.parent_id ?? null
      if (zone === 'before') return placeShelf(id, parent, t.id)
      const sibs = childrenOf(parent).filter(x => x.id !== id)
      return placeShelf(id, parent, sibs[sibs.findIndex(x => x.id === t.id) + 1]?.id ?? null)
    }
    const key = ev => {
      if (ev.key !== 'Escape' || !dragging) return
      ev.preventDefault()
      ev.stopPropagation()
      target = null
      up()
    }
    addEventListener('pointermove', move)
    addEventListener('pointerup', up)
    addEventListener('keydown', key, true)
  })
}

/* ---------- Books ---------- */

function shelfName() {
  if (state.shelf === 'home') return 'Home'
  if (state.shelf === 'reading') return 'In progress'
  if (state.shelf === 'series') return 'Series'
  if (state.shelf === 'finished') return 'Finished'
  if (state.shelf === 'hidden') return 'Hidden'
  if (state.shelf.startsWith('shelf:')) return shelfById(currentShelfId())?.name ?? 'Shelf'
  if (state.shelf.startsWith('format:')) return FORMAT_LABELS[state.shelf.slice(7)] ?? state.shelf.slice(7)
  if (state.shelf.startsWith('tag:')) return state.shelf.slice(4)
  return 'All books'
}

/* ---------- Home: a calm dashboard instead of every book at once ---------- */

function greeting(now = new Date()) {
  const hr = now.getHours()
  return hr < 5 ? 'Good evening' : hr < 12 ? 'Good morning' : hr < 18 ? 'Good afternoon' : 'Good evening'
}

/** "today", "yesterday", "3 days ago", "in March". */
function whenLabel(iso) {
  if (!iso) return ''
  const d = new Date(iso)
  const days = Math.floor((new Date().setHours(0, 0, 0, 0) - new Date(d).setHours(0, 0, 0, 0)) / 864e5)
  if (days <= 0) return 'today'
  if (days === 1) return 'yesterday'
  if (days < 7) return `${days} days ago`
  if (days < 28) return `${Math.round(days / 7)} week${days < 11 ? '' : 's'} ago`
  return `in ${d.toLocaleDateString(undefined, { month: 'long', ...(d.getFullYear() !== new Date().getFullYear() ? { year: 'numeric' } : {}) })}`
}

function progressBar(f, cls = 'home-bar') {
  return h('div', { class: cls, role: 'progressbar', 'aria-valuenow': Math.round(f * 100), 'aria-valuemin': 0, 'aria-valuemax': 100 },
    h('i', { style: { width: pct(f) } }))
}

/** "N more in the sidebar": on a phone slide the sidebar in; on a wide screen it's already there, so bring the shelves into view. */
function showMoreShelves() {
  if (matchMedia('(max-width: 760px)').matches) { $('#sidebar').classList.add('open'); return }
  const list = $('#user-shelves')
  list?.scrollIntoView({ block: 'nearest', behavior: 'smooth' })
  list?.querySelector('.shelf')?.focus({ preventScroll: true })
}

/** Right-click or long-press a book on Home for its menu. */
function homeBookEvents(el, book) {
  el.addEventListener('contextmenu', e => {
    e.preventDefault()
    e.stopPropagation()
    bookMenu([book.id], { at: e.clientX || e.clientY ? { x: e.clientX, y: e.clientY } : el })
  })
  onLongPress(el, () => bookMenu([book.id], { at: el }))
  return el
}

function homeSection(title, link, ...body) {
  return h('section', { class: 'home-section' },
    h('div', { class: 'home-section-head' },
      h('h2', {}, title),
      link ? h('button', { class: 'home-link', onclick: link.run }, link.label, icon('move')) : null),
    ...body)
}

function renderHome(show) {
  const el = $('#home')
  el.hidden = !show
  if (!show) return el.replaceChildren()
  const books = state.books
  const reading = books.filter(b => inProgress(b) && b.last_opened_at)
    .sort((a, b) => b.last_opened_at.localeCompare(a.last_opened_at))
  const finished = books.filter(b => b.finished_at).length
  const unread = books.filter(b => !b.finished_at && !(b.progress?.fraction > 0))
    .sort((a, b) => b.added_at.localeCompare(a.added_at))
  const now = new Date()

  // Greeting and a single quiet line of numbers.
  const hello = h('header', { class: 'home-hello' },
    h('p', { class: 'home-date' }, now.toLocaleDateString(undefined, { weekday: 'long', day: 'numeric', month: 'long' })),
    h('h1', {}, greeting(now)),
    h('p', { class: 'home-stats' }, [
      plural(books.length),
      reading.length ? `${reading.length} in progress` : null,
      finished ? `${finished} finished` : null,
    ].filter(Boolean).join(' · ')))

  // The book you're reading, large; others you've started beside it.
  const lead = reading[0] ?? unread[0] ?? null
  let now_ = null
  if (lead) {
    const started = inProgress(lead)
    const f = lead.progress?.fraction ?? 0
    const audio = isAudio(lead)
    const others = reading.slice(started ? 1 : 0, (started ? 1 : 0) + 3)
    now_ = h('section', { class: `home-now${others.length ? '' : ' solo'}` },
      homeBookEvents(h('div', { class: 'now-card' },
        h('button', { class: 'now-cover', 'aria-label': `${started ? 'Continue' : 'Start'} ${lead.title}`, onclick: () => openFresh(lead) }, coverEl({ ...lead, progress: null })),
        h('div', { class: 'now-meta' },
          h('p', { class: 'eyebrow' }, started ? `Continue ${audio ? 'listening' : 'reading'}` : 'Up next'),
          h('h2', { class: 'now-title' }, lead.title),
          h('p', { class: 'now-author' }, lead.authors.join(', ') || 'Unknown author'),
          started
            ? h('div', { class: 'now-progress' },
              progressBar(f),
              h('p', { class: 'now-pct' }, h('strong', {}, pct(f)), audio && leftLabel(lead) ? ` · ${leftLabel(lead)}` : ' read', ` · opened ${whenLabel(lead.last_opened_at)}`))
            : h('p', { class: 'now-pct' }, [audio && lead.duration_ms ? span(lead.duration_ms) : null, `Added ${whenLabel(lead.added_at)}`].filter(Boolean).join(' · ')),
          h('div', { class: 'now-actions' },
            h('button', { class: 'primary', onclick: () => openFresh(lead) }, icon(audio ? 'headphones' : 'open'), started ? 'Continue' : `Start ${audio ? 'listening' : 'reading'}`),
            h('button', { class: 'quiet-btn', onclick: () => showDetails(lead.id) }, 'Details')))), lead),
      others.length ? h('div', { class: 'now-others' },
        h('h3', {}, others.some(isAudio) ? 'Also in progress' : 'Also reading'),
        ...others.map(b => homeBookEvents(h('button', { class: 'other-row', onclick: () => openFresh(b) },
          coverEl({ ...b, progress: null }),
          h('span', { class: 'other-meta' },
            h('span', { class: 'other-title' }, b.title),
            h('span', { class: 'other-author' }, b.authors[0] ?? 'Unknown author'),
            h('span', { class: 'other-progress' }, progressBar(b.progress.fraction, 'home-bar thin'), h('span', {}, isAudio(b) && leftLabel(b) ? leftLabel(b) : pct(b.progress.fraction))))), b)),
        reading.length > others.length + (started ? 1 : 0)
          ? h('button', { class: 'home-link', onclick: () => selectShelf('reading') }, `All ${reading.length} in progress`, icon('move'))
          : null) : null)
  }

  // A single row of the newest books.
  const recent = [...books].sort((a, b) => b.added_at.localeCompare(a.added_at)).slice(0, 10)
  const recentSec = recent.length > 1 || !lead ? homeSection('Recently added', { label: 'All books', run: () => selectShelf('all') },
    h('div', { class: 'home-rail' }, ...recent.map(b => homeBookEvents(h('button', { class: 'home-book', onclick: () => openFresh(b), title: b.title },
      coverEl(b),
      h('span', { class: 'hb-title' }, b.title),
      h('span', { class: 'hb-author' }, b.authors[0] ?? 'Unknown author')), b)))) : null

  // Your top-level shelves, as small labelled cases.
  const top = state.shelves.filter(s => s.parent_id == null)
  const shelfSec = homeSection('Your shelves', null,
    h('div', { class: 'home-shelves' },
      ...top.slice(0, 8).map(s => {
        const ids = new Set([s.id, ...descendantsOf(s.id).map(x => x.id)])
        const covers = state.all.filter(b => !b.hidden && b.shelves.some(x => ids.has(x))).slice(0, 3)
        const tile = h('button', { class: 'home-shelf', style: s.color ? { '--c': s.color } : null, onclick: () => selectShelf(`shelf:${s.id}`) },
          h('span', { class: 'hs-name' }, spine(s.color), h('span', {}, s.name)),
          h('span', { class: 'hs-count' }, plural(s.total)),
          h('span', { class: 'hs-covers', 'aria-hidden': 'true' }, ...covers.map(b => coverEl({ ...b, progress: null }))))
        tile.addEventListener('contextmenu', e => { e.preventDefault(); shelfMenu(s.id, { at: { x: e.clientX, y: e.clientY } }) })
        onLongPress(tile, () => shelfMenu(s.id, { at: tile }))
        return tile
      }),
      top.length > 8 ? h('button', { class: 'home-shelf more', onclick: showMoreShelves }, h('span', { class: 'hs-name' }, `${top.length - 8} more`), h('span', { class: 'hs-count' }, 'in the sidebar')) : null,
      top.length ? null : h('button', { class: 'home-shelf new', onclick: () => newShelfDialog() },
        h('span', { class: 'hs-name' }, icon('plus'), h('span', {}, 'Make a shelf')),
        h('span', { class: 'hs-count' }, 'School, Summer reads, Favourites…'))))

  el.replaceChildren(...[hello, now_, recentSec, shelfSec].filter(Boolean))
}

/** What the grid shows: sub-shelves first, then books, with series stacked. */
function viewItems() {
  const books = state.books
  if (state.series != null) return seriesBooks(state.series).map(book => ({ book }))
  const items = []
  const sid = currentShelfId()
  if (sid != null && !state.search && state.pickFor == null) items.push(...childrenOf(sid).map(shelf => ({ shelf })))
  const seriesView = state.shelf === 'series'
  const group = seriesView || (state.groupSeries && !state.search && state.pickFor == null && !['hidden', 'reading'].includes(state.shelf))
  if (!group) return [...items, ...books.map(book => ({ book }))]
  const groups = new Map()
  for (const b of books) {
    const k = seriesKey(b.series)
    if (k) groups.set(k, [...(groups.get(k) ?? []), b])
  }
  const stacks = []
  const placed = new Set()
  for (const b of books) {
    const k = seriesKey(b.series)
    // One book of a series stays a book, except on the Series shelf.
    if (k && (groups.get(k).length > 1 || seriesView)) {
      if (!placed.has(k)) {
        placed.add(k)
        stacks.push({ series: k, books: groups.get(k).sort(byIndex) })
      }
    } else if (!seriesView) {
      stacks.push({ book: b })
    }
  }
  if (seriesView) stacks.sort((a, b) => seriesName(a.books).localeCompare(seriesName(b.books)))
  return [...items, ...stacks]
}

function crumb(label, run) {
  return h('button', { class: 'crumb', onclick: run }, label)
}

function renderCrumbs() {
  const nav = $('#crumbs')
  const sid = currentShelfId()
  const parts = []
  if (sid != null) {
    const path = shelfPath(sid)
    // In a series, the shelf you came from is a crumb too.
    for (const s of state.series != null ? path : path.slice(0, -1)) parts.push(crumb(s.name, () => selectShelf(`shelf:${s.id}`)))
  } else if (state.series != null) {
    const here = state.shelf
    parts.push(crumb(shelfName(), () => closeSeries(here)))
  }
  nav.hidden = !parts.length || !!state.search
  nav.replaceChildren(...parts.flatMap((p, i) => i ? [h('span', { class: 'crumb-sep', 'aria-hidden': 'true' }, '›'), p] : [p]))
  if (parts.length) nav.prepend(h('span', { class: 'crumb-back', 'aria-hidden': 'true' }, icon('undo')))
}

function renderHead() {
  renderCrumbs()
  const sid = currentShelfId()
  const s = sid != null ? shelfById(sid) : null
  const title = $('#shelf-title')
  const actions = $('#shelf-actions')
  actions.replaceChildren()
  $('#shelf-note').hidden = state.shelf !== 'hidden'

  if (state.series != null) {
    const books = seriesBooks(state.series)
    const name = seriesName(books)
    title.replaceChildren(h('span', { class: 'series-mark', 'aria-hidden': 'true' }, icon('series')), name)
    const authors = [...new Set(books.flatMap(b => b.authors.slice(0, 1)))]
    const done = books.filter(b => b.finished_at).length
    $('#shelf-count').textContent = [
      plural(books.length),
      authors.length === 1 ? authors[0] : authors.length ? `${authors.length} authors` : null,
      done ? (done === books.length ? 'all finished' : `${done} finished`) : null,
    ].filter(Boolean).join(' · ')
    const next = nextInSeries(books)
    const elsewhere = seriesBooks(state.series, state.all.filter(b => !b.hidden)).length - books.length
    if (!state.pickFor) {
      actions.append(...[
        next ? h('button', { class: 'small-btn primary', onclick: () => openFresh(next), title: next.title },
          icon(isAudio(next) ? 'headphones' : 'open'), (next.progress?.fraction ?? 0) > 0 ? `Continue ${seriesLabel(next) || ''}`.trim() : `${readVerb(next)} ${isAudio(next) ? 'to ' : ''}${seriesLabel(next) || 'next'}`) : null,
        elsewhere > 0 && state.shelf !== 'all' ? h('button', { class: 'small-btn', onclick: () => selectShelf('all', { series: state.series }), title: 'Show the whole series from All books' },
          `${elsewhere} more in your library`) : null,
        h('button', { class: 'icon-btn', 'aria-label': `${name} options`, title: 'Series options', onclick: e => seriesMenu(state.series, { at: e.currentTarget }) }, icon('more')),
      ].filter(Boolean))
    }
    return
  }

  title.replaceChildren(...[
    s ? spine(s.color) : null,
    state.search ? `Results for “${state.search}”` : shelfName(),
  ].filter(Boolean))
  if (state.search && !['all', 'home'].includes(state.shelf)) title.append(h('span', { class: 'in-shelf' }, ` in ${shelfName()}`))
  const stacks = state.items.filter(i => i.series).length
  const kids = state.items.filter(i => i.shelf).length
  $('#shelf-count').textContent = state.shelf === 'series'
    ? plural(stacks, 'series').replace('seriess', 'series')
    : [kids ? `${kids} ${kids === 1 ? 'shelf' : 'shelves'}` : null, kids && !state.books.length ? null : plural(state.books.length)].filter(Boolean).join(' · ')
  if (s && !state.pickFor) {
    actions.append(
      h('button', { class: 'small-btn', onclick: () => pickBooksFor(s.id) }, icon('plus'), 'Add books'),
      h('button', { class: 'icon-btn', 'aria-label': `${s.name} options`, title: 'Shelf options', onclick: e => shelfMenu(s.id, { at: e.currentTarget }) }, icon('more')))
  }
}

/** "Book 2", or "" for a book without a number. */
const seriesLabel = b => b.series_index != null ? `Book ${seriesNum(b.series_index)}` : ''

function bookCard(book) {
  const finished = !!book.finished_at
  const on = state.sel.has(book.id)
  const inSeries = state.series != null
  return h('button', {
    class: `card${on ? ' selected' : ''}${finished ? ' finished' : ''}`,
    'data-id': book.id,
    // In a series, drop books on each other to change the reading order.
    'data-drop': inSeries ? `order:${book.id}` : null,
    'aria-pressed': state.selecting ? String(on) : null,
  },
  h('span', { class: 'cover-wrap' },
    coverEl(book),
    h('span', { class: 'check', 'aria-hidden': 'true', title: 'Select' }, icon('check')),
    h('span', { class: 'info', title: 'More', role: 'button', 'aria-label': `More for ${book.title}` }, icon('more'))),
  h('div', { class: 'meta' },
    inSeries ? h('div', { class: 'num' }, seriesLabel(book) || 'Unnumbered') : null,
    h('div', { class: 'title' }, book.title),
    h('div', { class: 'author' }, book.authors.join(', ') || 'Unknown author'),
    finished ? h('div', { class: 'done' }, icon('check'), 'Finished') : null),
  h('span', { class: 'fmt' }, book.format),
  h('span', { class: 'pct' }, finished ? 'Done' : book.progress ? pct(book.progress.fraction) : ''))
}

/** A series folded into one stack of covers, in reading order. */
function seriesCard({ series: key, books }) {
  const on = books.every(b => state.sel.has(b.id))
  const name = seriesName(books)
  const done = books.filter(b => b.finished_at).length
  const next = nextInSeries(books)
  const front = next ?? books[0]
  const reading = books.some(b => !b.finished_at && (b.progress?.fraction ?? 0) > 0)
  const authors = [...new Set(books.flatMap(b => b.authors.slice(0, 1)))]
  return h('button', {
    class: `card stack${on ? ' selected' : ''}${done === books.length ? ' finished' : ''}`,
    'data-series': key,
    'aria-pressed': state.selecting ? String(on) : null,
    'aria-label': `${name}, series of ${plural(books.length)}`,
  },
  h('span', { class: 'cover-wrap' },
    h('span', { class: 'stack-back b2', 'aria-hidden': 'true' }, books[2] ? coverEl(books[2]) : null),
    h('span', { class: 'stack-back b1', 'aria-hidden': 'true' }, books[1] ? coverEl(books[1]) : null),
    coverEl({ ...front, progress: reading ? front.progress : null }),
    h('span', { class: 'stack-count', title: plural(books.length) }, books.length),
    h('span', { class: 'check', 'aria-hidden': 'true', title: 'Select the series' }, icon('check')),
    h('span', { class: 'info', title: 'More', role: 'button', 'aria-label': `More for ${name}` }, icon('more'))),
  h('div', { class: 'meta' },
    h('div', { class: 'title' }, name),
    h('div', { class: 'author' }, [authors.length === 1 ? authors[0] : authors.length > 1 ? `${authors[0]} and others` : null].filter(Boolean).join('')),
    h('div', { class: 'series-line' }, icon('series'), done === books.length ? `${plural(books.length)} · all finished` : done ? `${done} of ${books.length} finished` : plural(books.length))),
  h('span', { class: 'fmt' }, 'Series'),
  h('span', { class: 'pct' }, done ? `${done}/${books.length}` : ''))
}

/** A sub-shelf in its parent's grid: a little bookcase with a few covers. */
function shelfTile({ shelf: s }) {
  const ids = new Set([s.id, ...descendantsOf(s.id).map(x => x.id)])
  const covers = state.all.filter(b => !b.hidden && b.shelves.some(x => ids.has(x))).slice(0, 3)
  const kids = childrenOf(s.id).length
  return h('button', {
    class: 'card folder',
    'data-shelf-id': s.id,
    'data-drop': `shelf:${s.id}`,
    style: s.color ? { '--c': s.color } : null,
    'aria-label': `${s.name}, shelf with ${plural(s.total)}`,
  },
  h('span', { class: 'cover-wrap' },
    h('span', { class: `case${s.color ? '' : ' plain'}` },
      h('span', { class: 'case-books' }, ...covers.map((b, i) => {
        const c = coverEl({ ...b, progress: null })
        c.style.setProperty('--i', i)
        return c
      }), covers.length ? null : h('span', { class: 'case-empty' }, 'Empty')),
      h('span', { class: 'case-ledge', 'aria-hidden': 'true' })),
    h('span', { class: 'info', title: 'Shelf options', role: 'button', 'aria-label': `${s.name} options` }, icon('more'))),
  h('div', { class: 'meta' },
    h('div', { class: 'title' }, spine(s.color), h('span', {}, s.name)),
    h('div', { class: 'author' }, [plural(s.total), kids ? `${kids} ${kids === 1 ? 'shelf' : 'shelves'}` : null].filter(Boolean).join(' · '))),
  h('span', { class: 'fmt' }, 'Shelf'),
  h('span', { class: 'pct' }, ''))
}

function renderBooks() {
  const list = $('#books')
  state.items = viewItems()
  const home = onHome()
  const empty = !state.books.length && !state.search && ['all', 'home'].includes(state.shelf)
  $('#library-main').classList.toggle('on-home', home)
  if (home) state.items = []
  renderHead()
  renderHome(home && !empty)
  $('#empty').hidden = !empty
  $('.shelf-head').hidden = empty || home
  if (home) $('#crumbs').hidden = true
  list.hidden = empty || home
  list.classList.toggle('in-series', state.series != null)
  list.replaceChildren(...state.items.map(i => i.book ? bookCard(i.book) : i.series ? seriesCard(i) : shelfTile(i)))
  if (!state.items.length && !empty) list.append(emptyShelf())
}

function openSeries(key) {
  clearSelection({ quiet: true })
  closeDetails()
  state.series = key
  $('#library-scroll').scrollTop = 0
  renderBooks()
  syncSelection()
}

function closeSeries(shelf = state.shelf) {
  const key = state.series
  state.series = null
  clearSelection({ quiet: true })
  if (shelf !== state.shelf) return selectShelf(shelf)
  renderBooks()
  syncSelection()
  // Back where you were: on the stack you opened.
  const card = key && $(`#books .card[data-series="${CSS.escape(key)}"]`)
  card?.scrollIntoView({ block: 'nearest' })
  card?.focus({ preventScroll: true })
}

function emptyShelf() {
  if (state.search) return h('p', { class: 'no-match' }, 'No books match that search. Try a title, author, series or tag.')
  const sid = currentShelfId()
  if (sid != null) {
    return h('div', { class: 'shelf-empty' },
      h('div', { class: 'shelf-empty-art', 'aria-hidden': 'true' }, h('i'), h('i'), h('i')),
      h('h2', {}, 'Nothing on this shelf yet'),
      h('p', {}, isMobile
        ? 'Choose books to put here. You can also long-press books anywhere in your library and pick Add to shelf.'
        : 'Choose books to put here, or drag books from All books onto this shelf in the sidebar.'),
      h('div', { class: 'empty-actions' },
        h('button', { class: 'primary', onclick: () => pickBooksFor(sid) }, 'Choose books'),
        h('button', { onclick: () => newShelfInline({ parent: sid }) }, 'Make a shelf inside')))
  }
  if (state.shelf === 'series') {
    return h('div', { class: 'shelf-empty' },
      h('h2', {}, 'No series yet'),
      h('p', {}, 'Books that name a series in their details stack together here. To make one, select books, open ⋯ and choose Series.'))
  }
  if (state.shelf === 'hidden') return h('p', { class: 'no-match' }, 'No hidden books.')
  if (state.shelf === 'finished') return h('p', { class: 'no-match' }, 'Books you mark as finished show up here.')
  return h('p', { class: 'no-match' }, 'No books on this shelf yet.')
}

/* ---------- Selection ---------- */

function startSelecting(ids = [], { sticky = !ids.length } = {}) {
  closeDetails()
  state.selecting = true
  state.sticky = sticky
  for (const id of ids) state.sel.add(id)
  if (ids.length) state.anchor = ids.at(-1)
  syncSelection()
}

function clearSelection({ quiet = false } = {}) {
  state.sel.clear()
  state.selecting = false
  state.sticky = false
  state.anchor = null
  if (state.pickFor != null && !quiet) {
    const id = state.pickFor
    state.pickFor = null
    selectShelf(`shelf:${id}`)
    return
  }
  if (!quiet) syncSelection()
}

function toggle(id) {
  if (state.sel.has(id)) state.sel.delete(id)
  else state.sel.add(id)
  state.anchor = id
  state.selecting = state.sel.size > 0 || state.sticky || state.pickFor != null
  syncSelection()
}

/** Select or unselect several books at once (a series stack). */
function toggleMany(ids) {
  const all = ids.every(id => state.sel.has(id))
  for (const id of ids) all ? state.sel.delete(id) : state.sel.add(id)
  state.anchor = ids.at(-1)
  state.selecting = state.sel.size > 0 || state.sticky || state.pickFor != null
  syncSelection()
}

function selectRange(id) {
  const ids = displayIds()
  const a = ids.indexOf(state.anchor ?? id), b = ids.indexOf(id)
  if (a < 0 || b < 0) return toggle(id)
  const [lo, hi] = a < b ? [a, b] : [b, a]
  for (const x of ids.slice(lo, hi + 1)) state.sel.add(x)
  state.selecting = true
  syncSelection()
}

function selectAll() {
  const ids = displayIds()
  for (const id of ids) state.sel.add(id)
  state.selecting = ids.length > 0 || state.sticky
  syncSelection()
}

/** Reflect the selection on cards and swap the toolbar for the action bar. */
function syncSelection() {
  const on = state.selecting
  $('#library-view').classList.toggle('selecting', on)
  for (const card of $$('#books .card:not(.folder)')) {
    const yes = cardIds(card).every(id => state.sel.has(id))
    card.classList.toggle('selected', yes)
    if (on) card.setAttribute('aria-pressed', String(yes))
    else card.removeAttribute('aria-pressed')
  }
  $('#select-mode').classList.toggle('active', on)
  $('#select-mode').setAttribute('aria-pressed', String(on))
  renderSelectBar()
}

/** The book ids a card stands for: one book, or every book in a stack. */
function cardIds(card) {
  if (card.dataset.series != null) return state.items.find(i => i.series === card.dataset.series)?.books.map(b => b.id) ?? []
  return card.dataset.id ? [Number(card.dataset.id)] : []
}

const selectedBooks = () => state.books.filter(b => state.sel.has(b.id))

function barBtn(label, iconName, run, { cls = '', disabled = false, keepLabel = false } = {}) {
  return h('button', {
    class: `bar-btn ${cls}${keepLabel ? ' keep-label' : ''}`,
    title: label,
    'aria-label': label,
    disabled,
    onclick: e => run(e.currentTarget),
  }, icon(iconName), h('span', { class: 'bl' }, label))
}

function renderSelectBar() {
  const bar = $('#select-bar')
  bar.hidden = !state.selecting
  $('#main-toolbar').hidden = state.selecting
  if (!state.selecting) return
  const n = state.sel.size
  const none = n === 0
  const books = selectedBooks()

  if (state.pickFor != null) {
    const s = shelfById(state.pickFor)
    bar.replaceChildren(...[
      h('button', { class: 'icon-btn', 'aria-label': 'Cancel', title: 'Cancel (Esc)', onclick: () => clearSelection() }, icon('close')),
      h('div', { class: 'sel-count' }, h('strong', {}, none ? `Choose books for ${s?.name ?? 'the shelf'}` : `${n} selected`),
        none ? null : h('span', { class: 'muted' }, ` for ${s?.name ?? 'the shelf'}`)),
      h('span', { class: 'spacer' }),
      barBtn('Select all', 'all', selectAll, { cls: 'quiet' }),
      h('button', { class: 'primary', disabled: none, onclick: addPicked }, none ? 'Add to shelf' : `Add ${plural(n)}`),
    ].filter(Boolean))
    return
  }

  const sid = currentShelfId()
  const shelf = sid != null ? shelfById(sid) : null
  const allFinished = books.length && books.every(b => b.finished_at)
  const hiddenView = state.shelf === 'hidden'
  bar.replaceChildren(...[
    h('button', { class: 'icon-btn', 'aria-label': 'Done selecting', title: 'Done (Esc)', onclick: () => clearSelection() }, icon('close')),
    h('div', { class: 'sel-count', 'aria-live': 'polite' }, none ? 'Select books' : h('strong', {}, `${n} selected`)),
    n < displayIds().length ? barBtn('Select all', 'all', selectAll, { cls: 'quiet' }) : barBtn('Clear', 'remove', () => { state.sel.clear(); state.sticky = true; syncSelection() }, { cls: 'quiet' }),
    h('span', { class: 'spacer' }),
    barBtn('Add to shelf', 'shelf', el => shelfPicker([...state.sel], { at: el }), { disabled: none }),
    shelf ? barBtn('Move', 'move', el => movePicker([...state.sel], sid, { at: el }), { disabled: none }) : null,
    shelf ? barBtn(`Remove from ${shelf.name}`, 'remove', () => removeFromShelf([...state.sel], sid), { disabled: none, cls: 'wide-only-label' }) : null,
    barBtn(hiddenView ? 'Unhide' : 'Hide', hiddenView ? 'show' : 'hide', () => setHidden([...state.sel], !hiddenView), { disabled: none }),
    barBtn(allFinished ? 'Not finished' : 'Finished', allFinished ? 'undo' : 'check', () => setFinished([...state.sel], !allFinished), { disabled: none, cls: 'hide-narrow' }),
    barBtn('Delete', 'trash', () => deleteBooks([...state.sel]), { disabled: none, cls: 'danger-btn hide-narrow' }),
    barBtn('More', 'more', el => bookMenu([...state.sel], { at: el, fromBar: true }), { disabled: none }),
  ].filter(Boolean))
}

async function addPicked() {
  const id = state.pickFor
  const ids = [...state.sel]
  const before = new Set(state.books.filter(b => b.shelves.includes(id)).map(b => b.id))
  try {
    await api.shelfAdd(id, ids)
  } catch (e) {
    toast(String(e))
    return
  }
  const added = ids.filter(x => !before.has(x))
  state.pickFor = null
  state.sel.clear()
  state.selecting = false
  state.sticky = false
  selectShelf(`shelf:${id}`)
  toast(`Added ${plural(added.length)} to ${shelfById(id)?.name ?? 'the shelf'}`, 4000,
    added.length ? { label: 'Undo', run: () => api.shelfRemove(id, added).then(refresh) } : null)
}

/** Choose books from the whole library to put on a shelf. */
function pickBooksFor(id) {
  closeMenu()
  state.shelf = 'all'
  state.series = null
  state.search = ''
  $('#search').value = ''
  state.sel.clear()
  state.pickFor = id
  state.selecting = true
  state.sticky = true
  document.dispatchEvent(new CustomEvent('shelf-selected'))
  $('#sidebar').classList.remove('open')
  refresh()
}

/* ---------- Book actions (one book or a selection) ---------- */

function afterAction() {
  if (state.selecting && state.pickFor == null) clearSelection({ quiet: true })
  refresh()
}

function bookMenu(ids, { at, fromBar = false } = {}) {
  const books = ids.map(byId).filter(Boolean)
  if (!books.length) return
  const one = books.length === 1 ? books[0] : null
  const sid = currentShelfId()
  const shelf = sid != null ? shelfById(sid) : null
  const allFinished = books.every(b => b.finished_at)
  const allHidden = books.every(b => b.hidden)
  const tags = [...new Set(books.flatMap(b => b.tags))].sort()
  const inSeries = books.filter(b => seriesKey(b.series))
  const oneSeries = one && seriesKey(one.series)
  const pos = state.series != null && one ? seriesBooks(state.series).findIndex(b => b.id === one.id) : -1
  const count = state.series != null ? seriesBooks(state.series).length : 0
  menu([
    one && !fromBar && { label: openLabel(one), icon: isAudio(one) ? 'headphones' : 'open', run: () => openFresh(one) },
    one && !fromBar && { label: 'Details', icon: 'info', run: () => showDetails(one.id) },
    '-',
    !fromBar && { label: 'Add to shelf…', icon: 'shelf', run: () => shelfPicker(ids, { at }) },
    !fromBar && shelf && { label: 'Move to shelf…', icon: 'move', run: () => movePicker(ids, sid, { at }) },
    !fromBar && shelf && { label: `Remove from ${shelf.name}`, icon: 'remove', run: () => removeFromShelf(ids, sid) },
    { label: one ? 'New shelf with this book…' : 'New shelf with these…', icon: 'plus', run: () => newShelfFor(ids) },
    '-',
    oneSeries && state.series == null && !fromBar ? { label: `Open series “${one.series.trim()}”`, icon: 'series', run: () => openSeries(oneSeries) } : null,
    pos > 0 ? { label: 'Earlier in the series', icon: 'up', run: () => reorderSeries([one.id], seriesBooks(state.series)[pos - 1].id, false) } : null,
    pos >= 0 && pos < count - 1 ? { label: 'Later in the series', icon: 'down', run: () => reorderSeries([one.id], seriesBooks(state.series)[pos + 1].id, true) } : null,
    { label: inSeries.length ? (one ? 'Change series…' : 'Set series…') : 'Put in a series…', icon: 'series', run: () => seriesDialog(ids) },
    inSeries.length ? { label: one ? 'Take out of series' : 'Take out of their series', icon: 'remove', run: () => takeOutOfSeries(inSeries.map(b => b.id)) } : null,
    '-',
    { label: allFinished ? 'Mark as not finished' : 'Mark as finished', icon: allFinished ? 'undo' : 'check', run: () => setFinished(ids, !allFinished) },
    !fromBar && { label: allHidden ? 'Unhide' : 'Hide', icon: allHidden ? 'show' : 'hide', run: () => setHidden(ids, !allHidden) },
    { label: 'Add a tag…', icon: 'tag', run: () => addTag(ids) },
    tags.length ? { label: 'Remove a tag…', icon: 'tag', run: () => removeTagMenu(ids, tags, at) } : null,
    !fromBar && !state.selecting && !onHome() && { label: 'Select', icon: 'select', run: () => startSelecting(ids, { sticky: false }) },
    '-',
    { label: one ? 'Delete…' : `Delete ${plural(books.length)}…`, icon: 'trash', danger: true, run: () => deleteBooks(ids) },
  ], { at, title: one ? one.title : plural(books.length) })
}

/* ---------- Series actions ---------- */

const seriesSnapshot = ids => ids.map(byAnyId).filter(Boolean).map(b => ({ id: b.id, series: b.series ?? null, index: b.series_index ?? null }))
const byAnyId = id => byId(id) ?? state.all.find(b => b.id === id)

/** Change series and numbers, with Undo back to how they were. */
async function applySeries(entries, message) {
  const before = seriesSnapshot(entries.map(e => e.id))
  try {
    await api.setSeries(entries)
  } catch (e) {
    toast(String(e))
    return false
  }
  toast(message, 4000, { label: 'Undo', run: () => api.setSeries(before).then(refresh) })
  afterAction()
  if (state.selected && entries.some(e => e.id === state.selected.id)) showDetails(state.selected.id)
  return true
}

function seriesMenu(key, { at } = {}) {
  const books = seriesBooks(key)
  if (!books.length) return
  const ids = books.map(b => b.id)
  const name = seriesName(books)
  const next = nextInSeries(books)
  const sid = currentShelfId()
  const shelf = sid != null ? shelfById(sid) : null
  const allFinished = books.every(b => b.finished_at)
  menu([
    state.series !== key ? { label: 'Open series', icon: 'series', run: () => openSeries(key) } : null,
    next ? { label: `${(next.progress?.fraction ?? 0) > 0 ? 'Continue' : isAudio(next) ? 'Listen to' : 'Read'} ${seriesLabel(next) || `“${next.title}”`}`, icon: isAudio(next) ? 'headphones' : 'open', hint: (next.progress?.fraction ?? 0) > 0 ? pct(next.progress.fraction) : '', run: () => openFresh(next) } : null,
    '-',
    { label: 'Add series to shelf…', icon: 'shelf', run: () => shelfPicker(ids, { at }) },
    shelf ? { label: `Remove series from ${shelf.name}`, icon: 'remove', run: () => removeFromShelf(ids, sid) } : null,
    { label: allFinished ? 'Mark all as not finished' : 'Mark all as finished', icon: allFinished ? 'undo' : 'check', run: () => setFinished(ids, !allFinished) },
    { label: 'Rename series…', icon: 'rename', run: () => renameSeries(key) },
    { label: 'Number them in order…', icon: 'series', run: () => seriesDialog(ids) },
    !state.selecting ? { label: 'Select its books', icon: 'select', run: () => startSelecting(ids, { sticky: false }) } : null,
    { label: 'Hide series', icon: 'hide', run: () => setHidden(ids, true) },
    '-',
    { label: 'Unstack: take books out of series', icon: 'remove', run: () => takeOutOfSeries(ids) },
    { label: `Delete ${plural(books.length)}…`, icon: 'trash', danger: true, run: () => deleteBooks(ids) },
  ], { at, title: `${name} · ${plural(books.length)}` })
}

async function renameSeries(key) {
  // Every book in the series across the library, hidden ones too.
  const all = seriesBooks(key, state.all)
  const old = seriesName(all)
  const name = await promptText({ title: 'Rename series', label: `New name for ${plural(all.length)}`, value: old, ok: 'Rename' })
  if (!name || name === old) return
  const merging = state.all.some(b => seriesKey(b.series) === seriesKey(name) && seriesKey(b.series) !== key)
  const ok = await applySeries(all.map(b => ({ id: b.id, series: name, index: b.series_index ?? null })),
    merging ? `Joined “${old}” to the series “${name}”` : `Renamed the series to “${name}”`)
  if (ok && state.series === key) state.series = seriesKey(name)
}

async function takeOutOfSeries(ids) {
  const books = ids.map(byAnyId).filter(b => b && seriesKey(b.series))
  if (!books.length) return
  const names = [...new Set(books.map(b => b.series.trim()))]
  await applySeries(books.map(b => ({ id: b.id, series: null, index: null })),
    names.length === 1 ? `Took ${plural(books.length)} out of “${names[0]}”` : `Took ${plural(books.length)} out of their series`)
}

/**
 * Put books in a series. For several books, number them in the order shown
 * (or the series' own order if they're all in it already).
 */
function seriesDialog(ids) {
  closeMenu()
  const books = ids.map(byAnyId).filter(Boolean)
  if (!books.length) return
  const shown = displayIds()
  const order = (shown.length ? [...books].sort((a, b) => (shown.indexOf(a.id) + 1 || 1e9) - (shown.indexOf(b.id) + 1 || 1e9)) : books)
  const one = books.length === 1 ? books[0] : null
  const names = [...new Set(books.map(b => b.series?.trim()).filter(Boolean))]
  const same = names.length === 1 && books.every(b => seriesKey(b.series) === seriesKey(names[0]))
  const existing = new Map()
  for (const b of state.all) if (seriesKey(b.series)) existing.set(seriesKey(b.series), b.series.trim())
  const listId = `series-names-${Date.now()}`
  const name = h('input', { type: 'text', value: names.length === 1 ? names[0] : '', placeholder: 'e.g. Discworld', list: listId, maxlength: 200, autocomplete: 'off', 'aria-label': 'Series name' })
  const datalist = h('datalist', { id: listId }, ...[...existing.values()].sort().map(v => h('option', { value: v })))
  const number = h('input', { type: 'text', inputmode: 'decimal', value: one?.series_index ?? '', placeholder: '1', class: 'num-input', 'aria-label': 'Number in series' })
  const start = h('input', { type: 'text', inputmode: 'decimal', value: '1', class: 'num-input', 'aria-label': 'First number' })
  const renumber = h('input', { type: 'checkbox', checked: !same || books.some(b => b.series_index == null) })
  const msg = h('p', { class: 'small field-msg', 'aria-live': 'polite' })
  const preview = h('ol', { class: 'series-preview' })
  const drawPreview = () => {
    if (one) return
    const from = Number(start.value || 1)
    preview.hidden = !renumber.checked
    preview.replaceChildren(...order.slice(0, 6).map((b, i) => h('li', {}, h('span', { class: 'n' }, Number.isFinite(from) ? seriesNum(from + i) : '?'), b.title)),
      ...(order.length > 6 ? [h('li', { class: 'more' }, `and ${order.length - 6} more`)] : []))
  }
  renumber.addEventListener('change', drawPreview)
  start.addEventListener('input', drawPreview)
  const close = v => {
    dlg.remove()
    document.removeEventListener('keydown', onKey, true)
    return v
  }
  const onKey = e => { if (e.key === 'Escape') { e.stopImmediatePropagation(); close() } }
  const submit = async () => {
    const series = name.value.trim()
    if (!series) { msg.textContent = 'Give the series a name.'; name.focus(); return }
    let entries
    if (one) {
      const raw = String(number.value).trim()
      const idx = raw === '' ? null : Number(raw)
      if (raw !== '' && (!Number.isFinite(idx) || idx < 0)) { msg.textContent = 'The number must be 0 or more, like 3 or 2.5. Or leave it empty.'; number.focus(); return }
      entries = [{ id: one.id, series, index: idx }]
    } else if (renumber.checked) {
      const from = Number(String(start.value).trim() || 1)
      if (!Number.isFinite(from) || from < 0) { msg.textContent = 'Start from 0 or more, like 1.'; start.focus(); return }
      entries = order.map((b, i) => ({ id: b.id, series, index: from + i }))
    } else {
      entries = order.map(b => ({ id: b.id, series, index: seriesKey(b.series) === seriesKey(series) ? b.series_index ?? null : null }))
    }
    close()
    const key = seriesKey(series)
    const ok = await applySeries(entries, one ? `Put “${one.title}” in ${series}${entries[0].index != null ? ` as book ${seriesNum(entries[0].index)}` : ''}` : `Put ${plural(books.length)} in ${series}`)
    // Renamed the series you're looking at: follow it.
    if (ok && state.series != null && state.series !== key && entries.length === seriesBooks(state.series).length) {
      state.series = key
      refresh()
    }
  }
  const dlg = h('div', { class: 'modal lib-modal', role: 'dialog', 'aria-modal': 'true', 'aria-label': 'Series' },
    h('form', { class: 'modal-card series-dialog', onsubmit: e => { e.preventDefault(); submit() } },
      closeButton(() => close()),
      h('h3', {}, one ? `Series for “${one.title}”` : `Put ${plural(books.length)} in a series`),
      h('label', { class: 'field-label' }, 'Series', name, datalist),
      one
        ? h('label', { class: 'field-label' }, 'Number in the series', number, h('small', {}, 'Decides the reading order. 2.5 sits between 2 and 3.'))
        : h('div', { class: 'renumber' },
          h('label', { class: 'row' }, renumber, h('span', {}, 'Number them in the order shown, starting at'), start),
          preview),
      msg,
      h('div', { class: 'modal-actions' },
        h('button', { type: 'button', onclick: () => close() }, 'Cancel'),
        h('button', { type: 'submit', class: 'primary' }, 'Save'))))
  dlg.addEventListener('pointerdown', e => { if (e.target === dlg) close() })
  document.addEventListener('keydown', onKey, true)
  document.body.append(dlg)
  drawPreview()
  name.focus()
  name.select()
}

/**
 * In a series: put `ids` just before (or after) the book `targetId` and
 * number the whole series 1, 2, 3… in the new order.
 */
async function reorderSeries(ids, targetId, after) {
  if (state.series == null || ids.includes(targetId)) return
  const books = seriesBooks(state.series)
  const moving = books.filter(b => ids.includes(b.id))
  if (!moving.length) return
  const rest = books.filter(b => !ids.includes(b.id))
  const at = rest.findIndex(b => b.id === targetId) + (after ? 1 : 0)
  rest.splice(at, 0, ...moving)
  const changed = rest.some((b, i) => b.series_index !== i + 1)
  if (!changed) return
  const t = byId(targetId)
  await applySeries(rest.map((b, i) => ({ id: b.id, series: b.series, index: i + 1 })),
    moving.length === 1 ? `“${moving[0].title}” is now book ${rest.indexOf(moving[0]) + 1}` : `Moved ${plural(moving.length)} ${after ? 'after' : 'before'} “${t?.title}”`)
}

function newShelfFor(ids) {
  const open = $('#sidebar').offsetParent !== null && getComputedStyle($('#sidebar')).transform === 'none'
  const p = open ? newShelfInline({ bookIds: ids }) : newShelfDialog({ bookIds: ids })
  p.then(s => { if (s) afterAction() })
}

/**
 * Tick the shelves these books should be on. A shelf with only some of them
 * shows a dash; clicking it puts them all on.
 */
function shelfPicker(ids, { at, onDone } = {}) {
  let changed = false
  const books = () => ids.map(byId).filter(Boolean)
  const stateOf = s => {
    const n = books().filter(b => b.shelves.includes(s.id)).length
    return n === 0 ? 'off' : n === books().length ? 'on' : 'mixed'
  }
  const filter = h('input', { type: 'text', class: 'picker-filter', placeholder: state.shelves.length ? 'Find or make a shelf' : 'Name a new shelf', 'aria-label': 'Find or make a shelf', maxlength: 80, autocomplete: 'off' })
  const list = h('div', { class: 'picker-list', role: 'group' })
  const draw = () => {
    const q = filter.value.trim().toLowerCase()
    const shown = state.shelves.filter(s => !q || s.name.toLowerCase().includes(q))
    list.replaceChildren(...shown.map(s => {
      const st = stateOf(s)
      // A tree while browsing; the full path when filtering.
      const label = q && s.parent_id != null
        ? [h('span', { class: 'mi-path' }, `${shelfPath(s.id).slice(0, -1).map(x => x.name).join(' › ')} › `), s.name]
        : s.name
      return h('button', {
        class: `menu-item picker-row ${st}`,
        role: 'menuitemcheckbox',
        'aria-checked': st === 'on' ? 'true' : st === 'mixed' ? 'mixed' : 'false',
        'aria-label': pathLabel(s.id),
        style: !q && s.depth ? { paddingLeft: `${10 + s.depth * 18}px` } : null,
        onclick: () => flip(s),
      }, h('span', { class: 'box', 'aria-hidden': 'true' }, st === 'on' ? icon('check') : st === 'mixed' ? icon('remove') : null),
      spine(s.color), h('span', { class: 'mi-label' }, label), h('span', { class: 'mi-hint' }, s.count || ''))
    }))
    const exact = state.shelves.some(s => s.name.toLowerCase() === q)
    if (q && !exact) {
      list.append(h('button', { class: 'menu-item picker-new', onclick: create },
        h('span', { class: 'mi-icon' }, icon('plus')), h('span', { class: 'mi-label' }, `New shelf “${filter.value.trim()}”`)))
    } else if (!state.shelves.length) {
      list.append(h('p', { class: 'picker-hint' }, 'Type a name to make your first shelf, like School or Summer reads.'))
    }
  }
  const flip = async s => {
    const st = stateOf(s)
    const ids2 = books().map(b => b.id)
    try {
      if (st === 'on') {
        await api.shelfRemove(s.id, ids2)
        toast(`Removed ${plural(ids2.length)} from ${s.name}`, 4000, { label: 'Undo', run: () => api.shelfAdd(s.id, ids2).then(refresh) })
      } else {
        const add = books().filter(b => !b.shelves.includes(s.id)).map(b => b.id)
        await api.shelfAdd(s.id, add)
        toast(`Added ${plural(add.length)} to ${s.name}`, 4000, { label: 'Undo', run: () => api.shelfRemove(s.id, add).then(refresh) })
      }
      changed = true
      await refresh()
      draw()
    } catch (e) {
      toast(String(e))
    }
  }
  const create = async () => {
    const name = filter.value.trim()
    if (!name) return
    try {
      const s = await api.shelfCreate(name, nextColor())
      const add = books().map(b => b.id)
      await api.shelfAdd(s.id, add)
      toast(`Made “${s.name}” with ${plural(add.length)}`)
      filter.value = ''
      changed = true
      await refresh()
      draw()
    } catch (e) {
      toast(String(e))
    }
  }
  filter.addEventListener('input', draw)
  filter.addEventListener('keydown', e => {
    if (e.key === 'Enter') {
      e.preventDefault()
      const q = filter.value.trim().toLowerCase()
      const match = state.shelves.filter(s => s.name.toLowerCase().includes(q))
      const exact = state.shelves.find(s => s.name.toLowerCase() === q)
      if (exact) flip(exact)
      else if (q && match.length === 1) flip(match[0])
      else if (q) create()
    }
  })
  draw()
  const n = ids.length
  popover([
    h('div', { class: 'picker-head' }, n === 1 ? 'Shelves for this book' : `Shelves for ${plural(n)}`),
    filter, list,
  ], { at, title: null, className: 'picker', onClose: () => { if (changed) afterAction(); onDone?.() } })
}

function movePicker(ids, from, { at } = {}) {
  const others = state.shelves.filter(s => s.id !== from)
  const fromName = shelfById(from)?.name ?? 'this shelf'
  menu([
    ...others.map(s => ({ label: s.name, icon: s.depth ? null : 'shelf', indent: s.depth, hint: s.count || '', run: () => moveBooks(ids, from, s.id) })),
    others.length ? '-' : null,
    { label: 'New shelf…', icon: 'plus', run: async () => {
      const s = await newShelfDialog()
      if (s) moveBooks(ids, from, s.id)
    } },
  ], { at, title: `Move ${ids.length === 1 ? 'book' : plural(ids.length)} from ${fromName} to…` })
}

async function moveBooks(ids, from, to) {
  const onTo = new Set(ids.filter(id => byId(id)?.shelves.includes(to)))
  try {
    const moved = await api.shelfMove(from, to, ids)
    const toName = shelfById(to)?.name ?? 'shelf'
    toast(`Moved ${plural(moved)} to ${toName}`, 4000, {
      label: 'Undo',
      run: async () => {
        const fresh = ids.filter(id => !onTo.has(id))
        if (fresh.length) await api.shelfRemove(to, fresh)
        await api.shelfAdd(from, ids)
        refresh()
      },
    })
  } catch (e) {
    toast(String(e))
  }
  afterAction()
}

async function addToShelf(ids, shelfId) {
  const s = shelfById(shelfId)
  const add = ids.filter(id => !byId(id)?.shelves.includes(shelfId))
  try {
    await api.shelfAdd(shelfId, add)
  } catch (e) {
    toast(String(e))
    return
  }
  toast(add.length
    ? `Added ${plural(add.length)} to ${s?.name ?? 'shelf'}`
    : `${ids.length === 1 ? 'Already' : 'All already'} on ${s?.name ?? 'that shelf'}`, 4000,
  add.length ? { label: 'Undo', run: () => api.shelfRemove(shelfId, add).then(refresh) } : null)
  afterAction()
}

async function removeFromShelf(ids, shelfId) {
  const s = shelfById(shelfId)
  try {
    await api.shelfRemove(shelfId, ids)
  } catch (e) {
    toast(String(e))
    return
  }
  toast(`Removed ${plural(ids.length)} from ${s?.name ?? 'the shelf'}`, 4000,
    { label: 'Undo', run: () => api.shelfAdd(shelfId, ids).then(refresh) })
  afterAction()
}

async function setHidden(ids, hidden) {
  try {
    await api.setHidden(ids, hidden)
  } catch (e) {
    toast(String(e))
    return
  }
  toast(hidden
    ? `Hid ${plural(ids.length)}. Find ${ids.length === 1 ? 'it' : 'them'} under Hidden in the sidebar.`
    : `${plural(ids.length)} back in your library`, 5000,
  { label: 'Undo', run: () => api.setHidden(ids, !hidden).then(refresh) })
  if (state.selected && ids.includes(state.selected.id)) closeDetails()
  afterAction()
}

async function setFinished(ids, finished) {
  const was = ids.filter(id => !!byId(id)?.finished_at === finished)
  const change = ids.filter(id => !was.includes(id))
  try {
    await api.setFinished(change, finished)
  } catch (e) {
    toast(String(e))
    return
  }
  toast(finished ? `Marked ${plural(change.length)} as finished` : `Marked ${plural(change.length)} as not finished`, 4000,
    change.length ? { label: 'Undo', run: () => api.setFinished(change, !finished).then(refresh) } : null)
  afterAction()
}

async function addTag(ids) {
  const input = await promptText({ title: ids.length === 1 ? 'Add a tag' : `Tag ${plural(ids.length)}`, label: 'Tags, separated by commas', placeholder: 'e.g. fantasy, to-read', ok: 'Add tag' })
  if (!input) return
  // Edit details keeps tags as a comma-separated list, so a tag can't contain a comma.
  const tags = [...new Set(input.split(',').map(t => t.trim()).filter(Boolean))]
  if (!tags.length) return
  const added = []
  try {
    for (const tag of tags) {
      const add = ids.filter(id => !byId(id)?.tags.includes(tag))
      if (add.length) await api.addTag(add, tag)
      added.push({ tag, add })
    }
  } catch (e) {
    toast(String(e))
    if (added.length) afterAction()
    return
  }
  const n = new Set(added.flatMap(a => a.add)).size
  const undo = () => Promise.all(added.filter(a => a.add.length).map(a => api.removeTag(a.add, a.tag))).then(refresh)
  toast(`Tagged ${plural(n)} ${tags.map(t => `“${t}”`).join(', ')}`, 4000, n ? { label: 'Undo', run: undo } : null)
  afterAction()
}

function removeTagMenu(ids, tags, at) {
  menu(tags.map(t => ({
    label: t,
    icon: 'tag',
    run: async () => {
      const had = ids.filter(id => byId(id)?.tags.includes(t))
      try {
        await api.removeTag(had, t)
      } catch (e) {
        toast(String(e))
        return
      }
      toast(`Removed “${t}” from ${plural(had.length)}`, 4000, { label: 'Undo', run: () => api.addTag(had, t).then(refresh) })
      afterAction()
    },
  })), { at, title: 'Remove which tag?' })
}

async function deleteBooks(ids) {
  const books = ids.map(byId).filter(Boolean)
  if (!books.length) return
  const msg = books.length === 1
    ? `Delete “${books[0].title}” and its file from the library folder? Its highlights and notes go too. This can't be undone.`
    : `Delete ${plural(books.length)} and their files from the library folder? Their highlights and notes go too. This can't be undone.\n\nTo keep them but get them out of the way, choose Hide instead.`
  if (!(await api.confirm(msg, books.length === 1 ? 'Delete book' : `Delete ${plural(books.length)}`))) return
  let failed = []
  // Stop one that is playing: Windows won't delete a file in use.
  await releaseAudio(books.map(b => b.id))
  try {
    failed = await api.deleteBooks(books.map(b => b.id))
  } catch (e) {
    toast(`Could not delete: ${e}`)
    return
  }
  if (state.selected && ids.includes(state.selected.id)) closeDetails()
  const done = books.length - failed.length
  toast(failed.length ? `Deleted ${plural(done)}, ${failed.length} could not be deleted` : `Deleted ${plural(done)}`, failed.length ? 6000 : 3500)
  if (failed.length) console.warn('Delete failures', failed)
  afterAction()
}

/* ---------- Pointer: click, long-press, right-click, drag ---------- */

let suppressClick = false
function swallowNextClick() {
  suppressClick = true
  setTimeout(() => { suppressClick = false }, 0)
}

function wireBooks() {
  const list = $('#books')

  list.addEventListener('click', e => {
    if (suppressClick) { e.preventDefault(); return }
    const folder = e.target.closest('.folder')
    if (folder) {
      const sid = Number(folder.dataset.shelfId)
      if (e.target.closest('.info')) {
        e.stopPropagation()
        shelfMenu(sid, { at: e.target.closest('.info') })
      } else if (!state.selecting) {
        selectShelf(`shelf:${sid}`)
      }
      return
    }
    const stack = e.target.closest('.card.stack')
    if (stack) return clickStack(e, stack)
    const card = e.target.closest('.card')
    if (!card) return
    const id = Number(card.dataset.id)
    if (e.target.closest('.info')) {
      e.stopPropagation()
      const ids = state.sel.has(id) && state.sel.size > 1 ? [...state.sel] : [id]
      bookMenu(ids, { at: e.target.closest('.info') })
      return
    }
    if (e.target.closest('.check')) return toggle(id)
    if (e.shiftKey && (state.selecting || state.anchor != null)) return selectRange(id)
    if (state.selecting) return toggle(id)
    if (e.ctrlKey || e.metaKey || e.shiftKey) {
      startSelecting([id], { sticky: false })
      return
    }
    const book = byId(id)
    if (book) openFresh(book)
  })

  // Right-click: act on the selection if the book is in it, else on that book.
  list.addEventListener('contextmenu', e => {
    const card = e.target.closest('.card')
    if (!card) return
    e.preventDefault()
    const at = e.clientX || e.clientY ? { x: e.clientX, y: e.clientY } : card
    if (card.classList.contains('folder')) return shelfMenu(Number(card.dataset.shelfId), { at })
    const ids = cardIds(card)
    const inSel = ids.every(id => state.sel.has(id))
    if (card.dataset.series != null && !(inSel && state.sel.size > ids.length)) return seriesMenu(card.dataset.series, { at })
    bookMenu(inSel ? [...state.sel] : ids, { at })
  })

  // Long-press (touch) starts selecting, like Android's own apps. On a
  // sub-shelf it opens the shelf's menu.
  onLongPress(list, e => {
    const card = e.target.closest('.card')
    if (!card) return
    if (card.classList.contains('folder')) return shelfMenu(Number(card.dataset.shelfId), { at: card })
    const ids = cardIds(card)
    const inSel = ids.every(id => state.sel.has(id))
    if (!state.selecting) startSelecting(ids, { sticky: false })
    else if (!inSel) toggleMany(ids)
    else if (card.dataset.series != null && state.sel.size === ids.length) seriesMenu(card.dataset.series, { at: card })
    else bookMenu([...state.sel], { at: card })
  })

  // Mouse drag: books onto a shelf, Hidden or Finished in the sidebar.
  list.addEventListener('pointerdown', e => {
    if (e.button !== 0 || e.pointerType !== 'mouse') return
    const card = e.target.closest('.card')
    if (!card || card.classList.contains('folder') || e.target.closest('.info, .check')) return
    const sx = e.clientX, sy = e.clientY
    const move = ev => {
      if (Math.hypot(ev.clientX - sx, ev.clientY - sy) < 6) return
      cleanup()
      const own = cardIds(card)
      const ids = own.every(id => state.sel.has(id)) && own.length ? [...state.sel] : own
      dragBooks(ids, ev)
    }
    const cleanup = () => {
      removeEventListener('pointermove', move)
      removeEventListener('pointerup', cleanup)
    }
    addEventListener('pointermove', move)
    addEventListener('pointerup', cleanup)
  })
}

function clickStack(e, card) {
  const key = card.dataset.series
  const ids = cardIds(card)
  if (e.target.closest('.info')) {
    e.stopPropagation()
    const inSel = ids.every(id => state.sel.has(id)) && state.sel.size > ids.length
    return inSel ? bookMenu([...state.sel], { at: e.target.closest('.info') }) : seriesMenu(key, { at: e.target.closest('.info') })
  }
  if (e.target.closest('.check')) return toggleMany(ids)
  if (e.shiftKey && (state.selecting || state.anchor != null)) {
    selectRange(ids[0])
    return selectRange(ids.at(-1))
  }
  if (state.selecting) return toggleMany(ids)
  if (e.ctrlKey || e.metaKey) return startSelecting(ids, { sticky: false })
  openSeries(key)
}

function dropAction(target, ids, shift, ev) {
  if (!target) return null
  const d = target.dataset.drop
  const sid = currentShelfId()
  if (d?.startsWith('order:')) {
    const to = Number(d.slice(6))
    if (ids.includes(to)) return null
    const r = target.getBoundingClientRect()
    const after = ev ? ev.clientX > r.left + r.width / 2 : false
    const t = byId(to)
    return { label: `${after ? 'After' : 'Before'} ${seriesLabel(t) || `“${t?.title}”`}`, side: after ? 'after' : 'before', run: () => reorderSeries(ids, to, after) }
  }
  if (d === 'new') return { label: 'New shelf with these', run: () => newShelfFor(ids) }
  if (d === 'hidden') return { label: 'Hide', run: () => setHidden(ids, true) }
  if (d === 'finished') return { label: 'Mark finished', run: () => setFinished(ids, true) }
  if (d?.startsWith('shelf:')) {
    const to = Number(d.slice(6))
    const s = shelfById(to)
    if (to === sid) return null
    if (sid != null && shift) return { label: `Move to ${s?.name}`, run: () => moveBooks(ids, sid, to) }
    return { label: `Add to ${s?.name}`, run: () => addToShelf(ids, to) }
  }
  return null
}

function dragBooks(ids, startEvent) {
  closeMenu()
  const books = ids.map(byId).filter(Boolean)
  const stack = h('div', { class: 'ghost-stack' }, ...books.slice(0, 3).reverse().map((b, i, arr) => {
    const c = coverEl(b)
    c.style.setProperty('--i', arr.length - 1 - i)
    return c
  }))
  const label = h('div', { class: 'ghost-label' }, plural(books.length))
  const ghost = h('div', { class: 'drag-ghost' }, stack,
    books.length > 1 ? h('span', { class: 'ghost-count' }, books.length) : null, label)
  document.body.append(ghost)
  document.body.classList.add('book-drag')
  const sid = currentShelfId()
  let target = null
  let action = null
  const hint = sid != null ? ' · Shift to move' : ''
  let lastMove = startEvent
  const place = ev => {
    lastMove = ev
    ghost.style.transform = `translate(${ev.clientX + 14}px, ${ev.clientY + 10}px)`
    const t = document.elementFromPoint(ev.clientX, ev.clientY)?.closest('[data-drop]') ?? null
    if (t !== target) {
      target?.classList.remove('drop-target', 'drop-before', 'drop-after')
      target = t
    }
    action = dropAction(target, ids, ev.shiftKey, ev)
    target?.classList.toggle('drop-target', !!action)
    target?.classList.toggle('drop-before', action?.side === 'before')
    target?.classList.toggle('drop-after', action?.side === 'after')
    label.textContent = action ? action.label : `${plural(books.length)}${target ? '' : `${state.shelves.length ? ' · drop on a shelf' : ''}${hint}`}`
    ghost.classList.toggle('armed', !!action)
  }
  const end = ev => {
    removeEventListener('pointermove', place)
    removeEventListener('pointerup', end)
    removeEventListener('keydown', key, true)
    swallowNextClick()
    document.body.classList.remove('book-drag')
    target?.classList.remove('drop-target', 'drop-before', 'drop-after')
    if (ev && action) {
      target.classList.add('dropped')
      setTimeout(() => target.classList.remove('dropped'), 450)
      ghost.remove()
      action.run()
    } else {
      ghost.classList.add('fly-back')
      setTimeout(() => ghost.remove(), 180)
    }
  }
  const key = e => {
    if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); action = null; end(null) }
    if (e.key === 'Shift' && target) action = dropAction(target, ids, true, lastMove)
  }
  addEventListener('pointermove', place)
  addEventListener('pointerup', end)
  addEventListener('keydown', key, true)
  place(startEvent)
}

/** Rubber-band selection: drag across empty space to select covers (mouse). */
function wireMarquee() {
  const sc = $('#library-scroll')
  sc.addEventListener('pointerdown', e => {
    if (e.button !== 0 || e.pointerType !== 'mouse') return
    if (onHome() || e.target.closest('.card, button, input, select, a, .resume, #empty, .shelf-empty, .crumbs, #home')) return
    if (state.pickFor == null && !$('#books').contains(e.target) && e.target !== sc && !e.target.closest('.shelf-head')) return
    const r0 = sc.getBoundingClientRect()
    const sx = e.clientX - r0.left + sc.scrollLeft, sy = e.clientY - r0.top + sc.scrollTop
    const base = e.ctrlKey || e.metaKey || e.shiftKey ? new Set(state.sel) : new Set()
    let box = null, rects = null
    const move = ev => {
      const cx = ev.clientX - r0.left + sc.scrollLeft, cy = ev.clientY - r0.top + sc.scrollTop
      if (!box) {
        if (Math.hypot(cx - sx, cy - sy) < 5) return
        box = h('div', { class: 'marquee' })
        sc.append(box)
        document.body.classList.add('marqueeing')
        rects = $$('#books .card:not(.folder)').map(c => {
          const r = c.getBoundingClientRect()
          return { ids: cardIds(c), l: r.left - r0.left + sc.scrollLeft, t: r.top - r0.top + sc.scrollTop, r: r.right - r0.left + sc.scrollLeft, b: r.bottom - r0.top + sc.scrollTop }
        })
      }
      // Scroll when the pointer nears the top or bottom edge.
      if (ev.clientY > r0.bottom - 28) sc.scrollTop += 16
      else if (ev.clientY < r0.top + 28) sc.scrollTop -= 16
      const l = Math.min(sx, cx), t = Math.min(sy, cy), rr = Math.max(sx, cx), b = Math.max(sy, cy)
      Object.assign(box.style, { left: `${l}px`, top: `${t}px`, width: `${rr - l}px`, height: `${b - t}px` })
      state.sel = new Set(base)
      for (const c of rects) if (c.l < rr && c.r > l && c.t < b && c.b > t) for (const id of c.ids) state.sel.add(id)
      state.selecting = state.sel.size > 0 || state.sticky || state.pickFor != null
      syncSelection()
    }
    const up = () => {
      removeEventListener('pointermove', move)
      removeEventListener('pointerup', up)
      if (box) {
        box.remove()
        document.body.classList.remove('marqueeing')
        swallowNextClick()
      } else if (state.selecting && state.pickFor == null && !e.ctrlKey && !e.metaKey && !e.shiftKey) {
        // A plain click on empty space clears the selection, as in a file manager.
        clearSelection()
      }
    }
    addEventListener('pointermove', move)
    addEventListener('pointerup', up)
  })

  // Right-click on empty space.
  sc.addEventListener('contextmenu', e => {
    if (e.target.closest('.card, .resume, .home-book, .home-shelf, input')) return
    e.preventDefault()
    const sid = currentShelfId()
    const home = onHome()
    menu([
      state.books.length && !home ? { label: 'Select all', icon: 'all', hint: navigator.platform.startsWith('Mac') ? '⌘A' : 'Ctrl+A', run: () => { startSelecting([], { sticky: true }); selectAll() } } : null,
      { label: 'New shelf…', icon: 'plus', run: () => newShelfInline() },
      sid != null ? { label: 'New shelf inside this one…', icon: 'folder', run: () => newShelfInline({ parent: sid }) } : null,
      sid != null ? { label: 'Add books to this shelf…', icon: 'shelf', run: () => pickBooksFor(sid) } : null,
      state.series == null && !home ? { label: 'Group series into stacks', icon: 'stack', checked: state.groupSeries, run: () => setGroupSeries(!state.groupSeries) } : null,
      '-',
      { label: 'Add books from files…', icon: 'open', run: importFiles },
    ], { at: { x: e.clientX, y: e.clientY } })
  })
}

/**
 * On phones the sidebar slides over the page. Close it with its ×, a tap on
 * the dimmed page beside it, a swipe to the left, or Esc.
 */
function wireSidebarClose() {
  const side = $('#sidebar')
  const close = () => side.classList.remove('open')
  $('#sidebar-close').onclick = close
  $('#sidebar-scrim').addEventListener('click', close)
  let start = null
  side.addEventListener('touchstart', e => {
    const t = e.touches[0]
    start = e.touches.length === 1 ? { x: t.clientX, y: t.clientY } : null
  }, { passive: true })
  side.addEventListener('touchend', e => {
    if (!start) return
    const t = e.changedTouches[0]
    const dx = t.clientX - start.x, dy = t.clientY - start.y
    start = null
    if (dx < -60 && Math.abs(dx) > Math.abs(dy) * 1.5) close()
  })
  document.addEventListener('keydown', e => {
    if (e.key !== 'Escape' || !side.classList.contains('open') || editing(e) || menuOpen() || document.querySelector('.lib-modal')) return
    e.preventDefault()
    e.stopImmediatePropagation()
    close()
  }, true)
}

function onKey(e) {
  if ($('#library-view').hidden || editing(e) || menuOpen() || document.querySelector('.lib-modal') || settingsOpen()) return
  if (!$('#sources-view').hidden) {
    // Find books: Esc closes a source's settings panel; library shortcuts don't apply.
    if (e.key === 'Escape' && !$('#details').hidden) { e.preventDefault(); closeDetails() }
    return
  }
  const mod = e.ctrlKey || e.metaKey
  if (mod && e.key.toLowerCase() === 'a') {
    if (onHome()) return
    e.preventDefault()
    if (!state.selecting) startSelecting([], { sticky: true })
    selectAll()
  } else if (e.key === 'Escape') {
    if (state.selecting) { e.preventDefault(); clearSelection() }
    else if (!$('#details').hidden) closeDetails()
    else if (state.series != null) { e.preventDefault(); closeSeries() }
  } else if ((e.key === 'Delete' || (e.key === 'Backspace' && mod)) && state.sel.size) {
    e.preventDefault()
    deleteBooks([...state.sel])
  }
}

/* ---------- Details panel ---------- */

export async function showDetails(id) {
  const book = await api.getBook(id)
  state.selected = book
  const body = $('#details-body')
  const fmtSize = n => n > 1048576 ? `${(n / 1048576).toFixed(1)} MB` : `${Math.ceil(n / 1024)} KB`
  const onShelves = book.shelves.map(shelfById).filter(Boolean)
  body.replaceChildren(...[
    h('div', { class: 'big-cover' }, coverEl(book)),
    h('h2', {}, book.title),
    h('div', { class: 'by' }, book.authors.join(', ') || 'Unknown author', inProgress(book) && isAudio(book) && leftLabel(book) ? h('span', { class: 'by-left' }, leftLabel(book)) : null),
    h('div', { class: 'actions' },
      h('button', { class: 'primary', onclick: () => openFresh(book) }, openLabel(book)),
      h('button', { onclick: () => editDetails(book) }, 'Edit'),
      h('button', { class: 'icon-btn more-btn', 'aria-label': 'More', title: 'More', onclick: e => detailsMenu(book, e.currentTarget) }, icon('more'))),
    h('div', { class: 'details-shelves' },
      ...onShelves.map(s => h('button', { class: 'chip', onclick: () => selectShelf(`shelf:${s.id}`), title: `Open ${s.name}` }, spine(s.color), h('span', { class: 'chip-name' }, s.name))),
      h('button', { class: 'chip add', onclick: e => detailsShelfPicker(book, e.currentTarget) }, icon('plus'), onShelves.length ? 'Shelf' : 'Add to shelf')),
    book.description ? h('p', { class: 'desc' }, book.description) : null,
    h('dl', {},
      book.series ? [h('dt', {}, 'Series'), h('dd', {},
        h('button', { class: 'quiet-link', title: 'Show the series in order', onclick: () => { const k = seriesKey(book.series); closeDetails(); selectShelf('all', { series: k }) } },
          `${book.series.trim()}${book.series_index != null ? `, book ${seriesNum(book.series_index)}` : ''}`))] : null,
      book.narrator ? [h('dt', {}, 'Read by'), h('dd', {}, book.narrator)] : null,
      isAudio(book) && book.duration_ms ? [h('dt', {}, 'Length'), h('dd', {}, span(book.duration_ms))] : null,
      isAudio(book) && book.track_count ? [h('dt', {}, 'Tracks'), h('dd', {}, book.track_count)] : null,
      book.publisher ? [h('dt', {}, 'Publisher'), h('dd', {}, book.publisher)] : null,
      book.language ? [h('dt', {}, 'Language'), h('dd', {}, book.language)] : null,
      book.tags.length ? [h('dt', {}, 'Tags'), h('dd', {}, book.tags.join(', '))] : null,
      h('dt', {}, 'Format'), h('dd', {}, `${isAudio(book) ? 'Audiobook' : book.format.toUpperCase()}, ${fmtSize(book.file_size)}`),
      h('dt', {}, 'Added'), h('dd', {}, new Date(book.added_at).toLocaleDateString()),
      book.finished_at ? [h('dt', {}, 'Finished'), h('dd', {}, new Date(book.finished_at).toLocaleDateString())] : null),
    h('section', { class: 'details-cover', 'aria-labelledby': 'details-cover-title' },
      h('div', {},
        h('h3', { id: 'details-cover-title' }, 'Cover'),
        book.custom_cover
          ? h('button', { class: 'quiet-link', onclick: () => changeCover(book, () => api.clearCustomCover(book.id), 'Original cover restored') }, 'Go back to the original')
          : h('span', { class: 'muted' }, 'PNG or JPEG, up to 20 MB')),
      h('button', { onclick: () => uploadCover(book) }, 'Upload image')),
    h('p', { class: 'details-foot' },
      h('button', { class: 'quiet-link', onclick: () => setHidden([book.id], !book.hidden) }, book.hidden ? 'Unhide' : 'Hide from library'),
      h('button', { class: 'danger', onclick: () => removeBook(book) }, 'Delete from library')),
  ].filter(Boolean))
  $('#details').hidden = false
}

async function uploadCover(book) {
  let path
  try {
    path = await api.pickCover()
  } catch (e) {
    toast(`Could not open the file picker: ${e}`)
    return
  }
  if (path) await changeCover(book, () => api.setCustomCover(book.id, path), 'Cover updated')
}

async function changeCover(book, change, done) {
  try {
    await change()
  } catch (e) {
    toast(`Could not change the cover: ${e}`, 6000)
    return
  }
  toast(done)
  await refresh()
  if ($('#details').hidden || state.selected?.id !== book.id) return
  await showDetails(book.id)
  // The cover is at the top, and may have scrolled out of sight.
  $('#details').scrollTo({ top: 0, behavior: 'smooth' })
}

function detailsMenu(book, at) {
  // The book may not be in the current view (e.g. opened from search), so
  // make sure the actions can find it.
  if (!byId(book.id)) state.books.push(book)
  bookMenu([book.id], { at, fromBar: true })
}

function detailsShelfPicker(book, at) {
  if (!byId(book.id)) state.books.push(book)
  shelfPicker([book.id], {
    at,
    // Keep the chips in step once the picker closes.
    onDone: () => { if (!$('#details').hidden && state.selected?.id === book.id) showDetails(book.id) },
  })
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
  if (!byId(book.id)) state.books.push(book)
  await deleteBooks([book.id])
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

/** Document ids are often encoded paths ("primary%3ABooks%2Fx.epub"). */
function uriName(uri) {
  let last = uri.split('/').pop()
  try { last = decodeURIComponent(last) } catch {}
  return last.split(/[/:]/).pop() || 'book'
}

/** Android's own lists give ids without an extension ("audio:1234",
    "msf:56"). Those may be audio, and Rust finds out which are. */
function mayBeAudio({ name }) {
  const ext = /\.(\w+)$/.exec(name)?.[1]?.toLowerCase()
  return ext ? state.audioExtensions.includes(ext) : true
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
  const items = content.map(uri => ({ uri, name: uriName(uri) }))
  // Several audio files picked at once are the parts of a book (or a few
  // books), so they go in together to be sorted out. Everything else is one
  // book per file.
  const audio = items.filter(mayBeAudio)
  const together = audio.length > 1 ? audio : []
  const single = items.filter(x => !together.includes(x))
  const status = text => {
    $('#import-status').hidden = false
    $('#import-status').textContent = text
  }
  if (together.length) {
    status(`Importing ${together.length} files`)
    try {
      results.push(...await api.importAudioUris(together))
    } catch (e) {
      results.push({ status: 'failed', path: together[0].uri, error: String(e) })
    }
  }
  for (const [i, { uri, name }] of single.entries()) {
    status(`Importing ${i + 1} of ${single.length}`)
    try {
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
