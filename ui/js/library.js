import { api, isAndroid, isMobile } from './api.js'
import { $, $$, h, toast, debounce, coverColor, pct, prefs } from './util.js'
import { menu, popover, closeMenu, menuOpen, icon, promptText, onLongPress, lastPointer } from './menu.js'

const FORMAT_LABELS = {
  epub: 'EPUB', pdf: 'PDF', mobi: 'MOBI', azw3: 'AZW3', fb2: 'FB2', fbz: 'FB2 (zip)',
  cbz: 'Comics (CBZ)', cbr: 'Comics (CBR)', txt: 'Text',
}

// Shelf colours: light enough to read on the cloth sidebar and on paper.
const SHELF_COLORS = [
  ['Brass', '#c9a063'], ['Sage', '#8fb3a0'], ['Sky', '#7fa6c9'], ['Rose', '#d08a86'],
  ['Lavender', '#a99ac8'], ['Ochre', '#d1b04f'], ['Teal', '#6fb7b4'], ['Stone', '#b7b2a6'],
]

const state = {
  shelf: 'all', // 'all' | 'reading' | 'finished' | 'hidden' | 'shelf:3' | 'format:epub' | 'tag:x'
  search: '',
  sort: prefs.get('sort', 'recently_added'),
  layout: prefs.get('layout', 'grid'),
  books: [],
  shelves: [],
  counts: { finished: 0, hidden: 0 },
  selected: null, // the book in the details panel
  extensions: [],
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
const editing = e => e.target.closest?.('input, textarea, select, [contenteditable]')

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
  $('#select-mode').onclick = () => (state.selecting ? clearSelection() : startSelecting())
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

function selectShelf(shelf, { keepPick = false } = {}) {
  document.dispatchEvent(new CustomEvent('shelf-selected'))
  if (!keepPick) {
    state.pickFor = null
    clearSelection({ quiet: true })
  }
  state.shelf = shelf
  $('#sidebar').classList.remove('open')
  $('#library-scroll').scrollTop = 0
  refresh()
}

function currentQuery() {
  const q = { search: state.search || null, sort: state.sort, format: null, tag: null }
  if (state.shelf === 'reading') q.sort = 'recently_opened'
  if (state.shelf === 'finished') q.finished = true
  if (state.shelf === 'hidden') q.visibility = 'hidden'
  if (state.shelf.startsWith('shelf:')) q.shelf = currentShelfId()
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
    if (state.shelf === 'reading') list = list.filter(b => b.last_opened_at && !b.finished_at && (b.progress?.fraction ?? 0) < 0.99)
    state.books = list
    state.shelves = shelves
    // A shelf deleted elsewhere: fall back to all books.
    if (currentShelfId() != null && !shelfById(currentShelfId())) {
      state.shelf = 'all'
      return load()
    }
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

function renderUserShelves() {
  const nav = $('#user-shelves')
  if (nav.querySelector('.shelf-input')) return // don't yank a field from under the user
  nav.replaceChildren(...state.shelves.map(s => h('button', {
    class: `shelf user-shelf${state.shelf === `shelf:${s.id}` ? ' active' : ''}`,
    'data-shelf': `shelf:${s.id}`,
    'data-drop': `shelf:${s.id}`,
    'data-id': s.id,
    title: s.name,
  },
  h('span', { class: 'shelf-name' }, spine(s.color), h('span', { class: 'label' }, s.name)),
  h('span', { class: 'count' }, s.count || ''),
  h('span', { class: 'shelf-more', role: 'button', 'aria-label': `${s.name} options`, title: 'Options' }, icon('more')))))
  if (!state.shelves.length) {
    nav.append(h('button', { class: 'shelf ghost-shelf', 'data-drop': 'new', onclick: () => newShelfInline() },
      h('span', { class: 'shelf-name' }, spine(null), h('span', {}, 'Make a shelf'))))
  }
  nav.append(h('div', { class: 'shelf drop-new', 'data-drop': 'new', 'aria-hidden': 'true' },
    h('span', { class: 'shelf-name' }, icon('plus'), h('span', {}, 'New shelf with these'))))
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
    selectShelf(row.dataset.shelf)
  })
  nav.addEventListener('dblclick', e => {
    const row = e.target.closest('.user-shelf')
    if (row && !e.target.closest('.shelf-more')) renameShelfInline(Number(row.dataset.id))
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
  menu([
    { label: 'Open', icon: 'open', run: () => selectShelf(`shelf:${id}`) },
    { label: 'Add books…', icon: 'plus', run: () => pickBooksFor(id) },
    { label: 'Rename', icon: 'rename', run: () => renameShelfInline(id) },
    '-',
    { swatches: [['No colour', null], ...SHELF_COLORS], current: s.color ?? null, label: 'Shelf colour', run: c => setShelfColor(id, c) },
    '-',
    { label: 'Delete shelf…', icon: 'trash', danger: true, run: () => deleteShelf(id) },
  ], { at, title: s.name })
}

function nextColor() {
  const used = new Set(state.shelves.map(s => s.color))
  return (SHELF_COLORS.find(([, c]) => !used.has(c)) ?? SHELF_COLORS[state.shelves.length % SHELF_COLORS.length])[1]
}

/** Type a name straight into the sidebar. Resolves to the new shelf or null. */
function newShelfInline({ bookIds = [] } = {}) {
  const nav = $('#user-shelves')
  if (matchMedia('(max-width: 760px)').matches && !$('#sidebar').classList.contains('open')) {
    return newShelfDialog({ bookIds })
  }
  return new Promise(resolve => {
    const color = nextColor()
    nav.querySelector('.ghost-shelf')?.remove()
    const input = h('input', { class: 'shelf-input', type: 'text', placeholder: 'Shelf name', maxlength: 80, 'aria-label': 'New shelf name' })
    const row = h('div', { class: 'shelf editing' }, h('span', { class: 'shelf-name' }, spine(color), input))
    nav.querySelector('.drop-new').before(row)
    input.focus()
    let done = false
    const finish = async commit => {
      if (done) return
      const name = input.value.trim()
      if (commit && name) {
        try {
          const shelf = await api.shelfCreate(name, color)
          done = true
          row.remove()
          if (bookIds.length) await api.shelfAdd(shelf.id, bookIds)
          await refresh()
          toast(bookIds.length ? `Made “${shelf.name}” with ${plural(bookIds.length)}` : `Made “${shelf.name}”. Drag books onto it, or select books and choose Add to shelf.`, bookIds.length ? 3500 : 5000)
          resolve(shelf)
        } catch (e) {
          toast(String(e))
          input.focus()
        }
        return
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
    input.addEventListener('blur', () => setTimeout(() => finish(!!input.value.trim()), 0))
  })
}

async function newShelfDialog({ bookIds = [] } = {}) {
  const taken = new Set(state.shelves.map(s => s.name.toLowerCase()))
  const name = await promptText({
    title: 'New shelf',
    label: bookIds.length ? `Name a shelf for ${plural(bookIds.length)}` : 'Name',
    placeholder: 'School, Summer reads, Favourites…',
    ok: 'Make shelf',
    validate: v => taken.has(v.toLowerCase()) ? 'There is already a shelf with that name.' : null,
  })
  if (!name) return null
  try {
    const shelf = await api.shelfCreate(name, nextColor())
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
  const finish = async commit => {
    if (done) return
    const name = input.value.trim()
    if (commit && name && name !== s.name) {
      try {
        await api.shelfRename(id, name)
      } catch (e) {
        toast(String(e))
        input.focus()
        return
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
  input.addEventListener('blur', () => setTimeout(() => finish(true), 0))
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
  const msg = s.count
    ? `Delete the shelf “${s.name}”? Its ${plural(s.count)} stay in your library.`
    : `Delete the empty shelf “${s.name}”?`
  if (!(await api.confirm(msg, 'Delete shelf'))) return
  try {
    await api.shelfDelete(id)
    if (state.shelf === `shelf:${id}`) state.shelf = 'all'
    toast(`Deleted “${s.name}”`)
    refresh()
  } catch (e) {
    toast(String(e))
  }
}

/** Drag shelves up and down the sidebar to reorder them (mouse). */
function wireShelfReorder(nav) {
  nav.addEventListener('pointerdown', e => {
    const row = e.target.closest('.user-shelf')
    if (!row || e.button !== 0 || e.pointerType !== 'mouse' || e.target.closest('.shelf-more')) return
    const sx = e.clientX, sy = e.clientY
    let dragging = false, target = null, after = false
    const rows = () => $$('#user-shelves .user-shelf')
    const move = ev => {
      if (!dragging) {
        if (Math.hypot(ev.clientX - sx, ev.clientY - sy) < 5) return
        dragging = true
        row.classList.add('lifting')
        document.body.classList.add('reordering')
      }
      rows().forEach(r => r.classList.remove('insert-before', 'insert-after'))
      target = null
      for (const r of rows()) {
        const b = r.getBoundingClientRect()
        if (ev.clientY >= b.top && ev.clientY < b.bottom) {
          target = r
          after = ev.clientY > b.top + b.height / 2
        }
      }
      if (!target) {
        const list = rows()
        const first = list[0].getBoundingClientRect(), last = list.at(-1).getBoundingClientRect()
        if (ev.clientY < first.top) { target = list[0]; after = false }
        if (ev.clientY >= last.bottom) { target = list.at(-1); after = true }
      }
      if (target && target !== row) target.classList.add(after ? 'insert-after' : 'insert-before')
    }
    const up = async () => {
      removeEventListener('pointermove', move)
      removeEventListener('pointerup', up)
      if (!dragging) return
      swallowNextClick()
      row.classList.remove('lifting')
      document.body.classList.remove('reordering')
      rows().forEach(r => r.classList.remove('insert-before', 'insert-after'))
      if (!target || target === row) return
      const ids = rows().map(r => Number(r.dataset.id)).filter(id => id !== Number(row.dataset.id))
      const at = ids.indexOf(Number(target.dataset.id)) + (after ? 1 : 0)
      ids.splice(at, 0, Number(row.dataset.id))
      try {
        state.shelves = await api.shelvesReorder(ids)
        renderUserShelves()
      } catch (err) {
        toast(String(err))
      }
    }
    addEventListener('pointermove', move)
    addEventListener('pointerup', up)
  })
}

/* ---------- Books ---------- */

function coverEl(book) {
  const cover = h('div', { class: 'cover' })
  if (book.cover_path) {
    const img = h('img', { src: api.fileUrl(book.cover_path), loading: 'lazy', alt: '', draggable: 'false' })
    img.onerror = () => img.replaceWith(placeholder(book))
    cover.append(img)
  } else {
    cover.append(placeholder(book))
  }
  const f = book.progress?.fraction
  if (f > 0 && f < 0.995 && !book.finished_at) cover.append(h('span', { class: 'ribbon', title: `${pct(f)} read` }))
  return cover
}

function placeholder(book) {
  return h('div', { class: 'placeholder', style: { '--cloth': coverColor(book.title + book.authors.join()) } },
    h('div', { class: 't' }, book.title),
    book.authors.length ? h('div', { class: 'a' }, book.authors[0]) : null)
}

function shelfName() {
  if (state.shelf === 'reading') return 'Continue reading'
  if (state.shelf === 'finished') return 'Finished'
  if (state.shelf === 'hidden') return 'Hidden'
  if (state.shelf.startsWith('shelf:')) return shelfById(currentShelfId())?.name ?? 'Shelf'
  if (state.shelf.startsWith('format:')) return FORMAT_LABELS[state.shelf.slice(7)] ?? state.shelf.slice(7)
  if (state.shelf.startsWith('tag:')) return state.shelf.slice(4)
  return 'All books'
}

function renderContinue() {
  const sec = $('#continue')
  const reading = state.shelf === 'all' && !state.search && !state.pickFor
    ? state.books
      .filter(b => b.last_opened_at && !b.finished_at && (b.progress?.fraction ?? 0) > 0 && b.progress.fraction < 0.995)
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

function renderHead() {
  const n = state.books.length
  const sid = currentShelfId()
  const s = sid != null ? shelfById(sid) : null
  const title = $('#shelf-title')
  title.replaceChildren(...[
    s ? spine(s.color) : null,
    state.search ? `Results for “${state.search}”` : shelfName(),
  ].filter(Boolean))
  if (state.search && state.shelf !== 'all') title.append(h('span', { class: 'in-shelf' }, ` in ${shelfName()}`))
  $('#shelf-count').textContent = plural(n)
  const actions = $('#shelf-actions')
  actions.replaceChildren()
  if (s && !state.pickFor) {
    actions.append(
      h('button', { class: 'small-btn', onclick: () => pickBooksFor(s.id) }, icon('plus'), 'Add books'),
      h('button', { class: 'icon-btn', 'aria-label': `${s.name} options`, title: 'Shelf options', onclick: e => shelfMenu(s.id, { at: e.currentTarget }) }, icon('more')))
  }
  $('#shelf-note').hidden = state.shelf !== 'hidden'
}

function bookCard(book) {
  const finished = !!book.finished_at
  const on = state.sel.has(book.id)
  return h('button', {
    class: `card${on ? ' selected' : ''}${finished ? ' finished' : ''}`,
    'data-id': book.id,
    'aria-pressed': state.selecting ? String(on) : null,
  },
  h('span', { class: 'cover-wrap' },
    coverEl(book),
    h('span', { class: 'check', 'aria-hidden': 'true', title: 'Select' }, icon('check')),
    h('span', { class: 'info', title: 'More', role: 'button', 'aria-label': `More for ${book.title}` }, icon('more'))),
  h('div', { class: 'meta' },
    h('div', { class: 'title' }, book.title),
    h('div', { class: 'author' }, book.authors.join(', ') || 'Unknown author'),
    finished ? h('div', { class: 'done' }, icon('check'), 'Finished') : null),
  h('span', { class: 'fmt' }, book.format),
  h('span', { class: 'pct' }, finished ? 'Done' : book.progress ? pct(book.progress.fraction) : ''))
}

function renderBooks() {
  const list = $('#books')
  renderHead()
  renderContinue()
  const empty = !state.books.length && !state.search && state.shelf === 'all'
  $('#empty').hidden = !empty
  $('.shelf-head').hidden = empty
  list.hidden = empty
  list.replaceChildren(...state.books.map(bookCard))
  if (!state.books.length && !empty) list.append(emptyShelf())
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
      h('button', { class: 'primary', onclick: () => pickBooksFor(sid) }, 'Choose books'))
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

function selectRange(id) {
  const ids = state.books.map(b => b.id)
  const a = ids.indexOf(state.anchor ?? id), b = ids.indexOf(id)
  if (a < 0 || b < 0) return toggle(id)
  const [lo, hi] = a < b ? [a, b] : [b, a]
  for (const x of ids.slice(lo, hi + 1)) state.sel.add(x)
  state.selecting = true
  syncSelection()
}

function selectAll() {
  for (const b of state.books) state.sel.add(b.id)
  state.selecting = state.books.length > 0 || state.sticky
  syncSelection()
}

/** Reflect the selection on cards and swap the toolbar for the action bar. */
function syncSelection() {
  const on = state.selecting
  $('#library-view').classList.toggle('selecting', on)
  for (const card of $$('#books .card')) {
    const yes = state.sel.has(Number(card.dataset.id))
    card.classList.toggle('selected', yes)
    if (on) card.setAttribute('aria-pressed', String(yes))
    else card.removeAttribute('aria-pressed')
  }
  $('#select-mode').classList.toggle('active', on)
  $('#select-mode').setAttribute('aria-pressed', String(on))
  renderSelectBar()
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
    n < state.books.length ? barBtn('Select all', 'all', selectAll, { cls: 'quiet' }) : barBtn('Clear', 'remove', () => { state.sel.clear(); state.sticky = true; syncSelection() }, { cls: 'quiet' }),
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
  menu([
    one && !fromBar && { label: one.progress && !one.finished_at ? `Resume at ${pct(one.progress.fraction)}` : 'Read', icon: 'open', run: () => openFresh(one) },
    one && !fromBar && { label: 'Details', icon: 'info', run: () => showDetails(one.id) },
    '-',
    !fromBar && { label: 'Add to shelf…', icon: 'shelf', run: () => shelfPicker(ids, { at }) },
    !fromBar && shelf && { label: 'Move to shelf…', icon: 'move', run: () => movePicker(ids, sid, { at }) },
    !fromBar && shelf && { label: `Remove from ${shelf.name}`, icon: 'remove', run: () => removeFromShelf(ids, sid) },
    { label: one ? 'New shelf with this book…' : 'New shelf with these…', icon: 'plus', run: () => newShelfFor(ids) },
    '-',
    { label: allFinished ? 'Mark as not finished' : 'Mark as finished', icon: allFinished ? 'undo' : 'check', run: () => setFinished(ids, !allFinished) },
    !fromBar && { label: allHidden ? 'Unhide' : 'Hide', icon: allHidden ? 'show' : 'hide', run: () => setHidden(ids, !allHidden) },
    { label: 'Add a tag…', icon: 'tag', run: () => addTag(ids) },
    tags.length ? { label: 'Remove a tag…', icon: 'tag', run: () => removeTagMenu(ids, tags, at) } : null,
    !fromBar && !state.selecting && { label: 'Select', icon: 'select', run: () => startSelecting(ids, { sticky: false }) },
    '-',
    { label: one ? 'Delete…' : `Delete ${plural(books.length)}…`, icon: 'trash', danger: true, run: () => deleteBooks(ids) },
  ], { at, title: one ? one.title : plural(books.length) })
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
      return h('button', {
        class: `menu-item picker-row ${st}`,
        role: 'menuitemcheckbox',
        'aria-checked': st === 'on' ? 'true' : st === 'mixed' ? 'mixed' : 'false',
        onclick: () => flip(s),
      }, h('span', { class: 'box', 'aria-hidden': 'true' }, st === 'on' ? icon('check') : st === 'mixed' ? icon('remove') : null),
      spine(s.color), h('span', { class: 'mi-label' }, s.name), h('span', { class: 'mi-hint' }, s.count || ''))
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
    ...others.map(s => ({ label: s.name, icon: 'shelf', hint: s.count || '', run: () => moveBooks(ids, from, s.id) })),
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
  const tag = await promptText({ title: ids.length === 1 ? 'Add a tag' : `Tag ${plural(ids.length)}`, label: 'Tag', placeholder: 'e.g. fantasy, to-read', ok: 'Add tag' })
  if (!tag) return
  const add = ids.filter(id => !byId(id)?.tags.includes(tag))
  try {
    await api.addTag(add, tag)
  } catch (e) {
    toast(String(e))
    return
  }
  toast(`Tagged ${plural(add.length)} “${tag}”`, 4000, add.length ? { label: 'Undo', run: () => api.removeTag(add, tag).then(refresh) } : null)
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
    const id = Number(card.dataset.id)
    const ids = state.sel.has(id) ? [...state.sel] : [id]
    const at = e.clientX || e.clientY ? { x: e.clientX, y: e.clientY } : card
    bookMenu(ids, { at })
  })

  // Long-press (touch) starts selecting, like Android's own apps.
  onLongPress(list, e => {
    const card = e.target.closest('.card')
    if (!card) return
    const id = Number(card.dataset.id)
    if (!state.selecting) startSelecting([id], { sticky: false })
    else if (!state.sel.has(id)) toggle(id)
    else bookMenu([...state.sel], { at: card })
  })

  // Mouse drag: books onto a shelf, Hidden or Finished in the sidebar.
  list.addEventListener('pointerdown', e => {
    if (e.button !== 0 || e.pointerType !== 'mouse') return
    const card = e.target.closest('.card')
    if (!card || e.target.closest('.info, .check')) return
    const sx = e.clientX, sy = e.clientY
    const move = ev => {
      if (Math.hypot(ev.clientX - sx, ev.clientY - sy) < 6) return
      cleanup()
      const id = Number(card.dataset.id)
      const ids = state.sel.has(id) ? [...state.sel] : [id]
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

function dropAction(target, ids, shift) {
  if (!target) return null
  const d = target.dataset.drop
  const sid = currentShelfId()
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
  const place = ev => {
    ghost.style.transform = `translate(${ev.clientX + 14}px, ${ev.clientY + 10}px)`
    const t = document.elementFromPoint(ev.clientX, ev.clientY)?.closest('[data-drop]') ?? null
    if (t !== target) {
      target?.classList.remove('drop-target')
      target = t
    }
    action = dropAction(target, ids, ev.shiftKey)
    target?.classList.toggle('drop-target', !!action)
    label.textContent = action ? action.label : `${plural(books.length)}${target ? '' : `${state.shelves.length ? ' · drop on a shelf' : ''}${hint}`}`
    ghost.classList.toggle('armed', !!action)
  }
  const end = ev => {
    removeEventListener('pointermove', place)
    removeEventListener('pointerup', end)
    removeEventListener('keydown', key, true)
    swallowNextClick()
    document.body.classList.remove('book-drag')
    target?.classList.remove('drop-target')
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
    if (e.key === 'Shift' && target) action = dropAction(target, ids, true)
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
    if (e.target.closest('.card, button, input, select, a, .resume, #empty, .shelf-empty')) return
    if (state.pickFor == null && !$('#books').contains(e.target) && e.target !== sc && !e.target.closest('.shelf-head, #continue')) return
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
        rects = $$('#books .card').map(c => {
          const r = c.getBoundingClientRect()
          return { id: Number(c.dataset.id), l: r.left - r0.left + sc.scrollLeft, t: r.top - r0.top + sc.scrollTop, r: r.right - r0.left + sc.scrollLeft, b: r.bottom - r0.top + sc.scrollTop }
        })
      }
      // Scroll when the pointer nears the top or bottom edge.
      if (ev.clientY > r0.bottom - 28) sc.scrollTop += 16
      else if (ev.clientY < r0.top + 28) sc.scrollTop -= 16
      const l = Math.min(sx, cx), t = Math.min(sy, cy), rr = Math.max(sx, cx), b = Math.max(sy, cy)
      Object.assign(box.style, { left: `${l}px`, top: `${t}px`, width: `${rr - l}px`, height: `${b - t}px` })
      state.sel = new Set(base)
      for (const c of rects) if (c.l < rr && c.r > l && c.t < b && c.b > t) state.sel.add(c.id)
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
    if (e.target.closest('.card, .resume, input')) return
    e.preventDefault()
    const sid = currentShelfId()
    menu([
      state.books.length ? { label: 'Select all', icon: 'all', hint: navigator.platform.startsWith('Mac') ? '⌘A' : 'Ctrl+A', run: () => { startSelecting([], { sticky: true }); selectAll() } } : null,
      { label: 'New shelf…', icon: 'plus', run: () => newShelfInline() },
      sid != null ? { label: 'Add books to this shelf…', icon: 'shelf', run: () => pickBooksFor(sid) } : null,
      '-',
      { label: 'Add books from files…', icon: 'open', run: importFiles },
    ], { at: { x: e.clientX, y: e.clientY } })
  })
}

function onKey(e) {
  if ($('#library-view').hidden || editing(e) || menuOpen() || document.querySelector('.lib-modal')) return
  if (!$('#sources-view').hidden) return
  const mod = e.ctrlKey || e.metaKey
  if (mod && e.key.toLowerCase() === 'a') {
    e.preventDefault()
    if (!state.selecting) startSelecting([], { sticky: true })
    selectAll()
  } else if (e.key === 'Escape') {
    if (state.selecting) { e.preventDefault(); clearSelection() }
    else if (!$('#details').hidden) closeDetails()
  } else if ((e.key === 'Delete' || (e.key === 'Backspace' && mod)) && state.sel.size) {
    e.preventDefault()
    deleteBooks([...state.sel])
  }
}

/* ---------- Details panel ---------- */

async function showDetails(id) {
  const book = await api.getBook(id)
  state.selected = book
  const body = $('#details-body')
  const fmtSize = n => n > 1048576 ? `${(n / 1048576).toFixed(1)} MB` : `${Math.ceil(n / 1024)} KB`
  const onShelves = book.shelves.map(shelfById).filter(Boolean)
  body.replaceChildren(...[
    h('div', { class: 'big-cover' }, coverEl(book)),
    h('h2', {}, book.title),
    h('div', { class: 'by' }, book.authors.join(', ') || 'Unknown author'),
    h('div', { class: 'actions' },
      h('button', { class: 'primary', onclick: () => openFresh(book) }, book.progress && !book.finished_at ? `Resume at ${pct(book.progress.fraction)}` : 'Read'),
      h('button', { onclick: () => editDetails(book) }, 'Edit'),
      h('button', { class: 'icon-btn more-btn', 'aria-label': 'More', title: 'More', onclick: e => detailsMenu(book, e.currentTarget) }, icon('more'))),
    h('div', { class: 'details-shelves' },
      ...onShelves.map(s => h('button', { class: 'chip', onclick: () => selectShelf(`shelf:${s.id}`), title: `Open ${s.name}` }, spine(s.color), s.name)),
      h('button', { class: 'chip add', onclick: e => detailsShelfPicker(book, e.currentTarget) }, icon('plus'), onShelves.length ? 'Shelf' : 'Add to shelf')),
    book.description ? h('p', { class: 'desc' }, book.description) : null,
    h('dl', {},
      book.series ? [h('dt', {}, 'Series'), h('dd', {}, `${book.series}${book.series_index != null ? ` #${book.series_index}` : ''}`)] : null,
      book.publisher ? [h('dt', {}, 'Publisher'), h('dd', {}, book.publisher)] : null,
      book.language ? [h('dt', {}, 'Language'), h('dd', {}, book.language)] : null,
      book.tags.length ? [h('dt', {}, 'Tags'), h('dd', {}, book.tags.join(', '))] : null,
      h('dt', {}, 'Format'), h('dd', {}, `${book.format.toUpperCase()}, ${fmtSize(book.file_size)}`),
      h('dt', {}, 'Added'), h('dd', {}, new Date(book.added_at).toLocaleDateString()),
      book.finished_at ? [h('dt', {}, 'Finished'), h('dd', {}, new Date(book.finished_at).toLocaleDateString())] : null),
    h('p', { class: 'details-foot' },
      h('button', { class: 'quiet-link', onclick: () => setHidden([book.id], !book.hidden) }, book.hidden ? 'Unhide' : 'Hide from library'),
      h('button', { class: 'danger', onclick: () => removeBook(book) }, 'Delete from library')),
  ].filter(Boolean))
  $('#details').hidden = false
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
