// Highlights, notes and bookmarks: the selection popup, drawing highlights on
// the page, the bookmark ribbon, the notes panel and Markdown export.

import { api, isMobile } from './api.js'
import { $, h, toast, debounce } from './util.js'
import { HIGHLIGHT_COLORS } from './reader-themes.js'

let ctx
let view = null
let book = null
let list = []
const byLoc = new Map()
const sectionOf = new Map()
let Overlayer, CFI
// A tap that landed on a highlight; the reader checks it so the same tap
// doesn't also toggle the bars.
let annotationTapped = false
// What the popup is acting on: { kind: 'new', index, range, text } or
// { kind: 'existing', ann, range }.
let current = null

const colorOf = a => HIGHLIGHT_COLORS[a.color]?.color ?? HIGHLIGHT_COLORS.yellow.color

export function initNotes(c) {
  ctx = c
  $('#notes-export').onclick = exportNotes
  $('#note-cancel').onclick = closeNoteEditor
  $('#note-close').onclick = closeNoteEditor
  $('#note-save').onclick = saveNote
  $('#note-text').addEventListener('keydown', e => {
    if (e.key === 'Enter' && (e.ctrlKey || e.metaKey)) saveNote()
    if (e.key === 'Escape') { e.stopPropagation(); closeNoteEditor() }
  })
  $('#note-dialog').addEventListener('click', e => { if (e.target.id === 'note-dialog') closeNoteEditor() })
  // Anything that moves the page or opens a panel puts the popup away.
  document.addEventListener('pointerdown', e => {
    if (!$('#sel-pop').hidden && !e.target.closest('#sel-pop')) hidePop()
  })
}

export const consumeAnnotationTap = () => {
  const t = annotationTapped
  annotationTapped = false
  return t
}

/** Load and draw a book's annotations. Call once the view has opened. */
export async function attach(v, b) {
  if (!Overlayer) {
    ;({ Overlayer } = await import('../vendor/foliate-js/overlayer.js'))
    CFI = await import('../vendor/foliate-js/epubcfi.js')
  }
  view = v
  book = b
  list = []
  byLoc.clear()
  sectionOf.clear()
  hidePop()
  v.addEventListener('draw-annotation', onDraw)
  v.addEventListener('show-annotation', onShow)
  v.addEventListener('create-overlay', ({ detail: { index } }) => {
    if (view !== v) return
    for (const a of list) {
      if (a.kind !== 'highlight') continue
      const i = sectionOf.get(a.location)
      if (i == null || i === index) draw(a)
    }
  })
  let loaded = []
  try {
    loaded = await api.annotations(b.id)
  } catch (e) {
    console.warn('Could not load highlights', e)
    toast('Could not load your highlights for this book.')
  }
  if (view !== v) return
  list = loaded
  for (const a of list) byLoc.set(a.location, a)
  for (const a of list) if (a.kind === 'highlight') draw(a)
  renderList()
  updateBookmarkState()
}

export function detach() {
  hidePop()
  closeNoteEditor()
  view = null
  book = null
  list = []
  byLoc.clear()
  $('#notes-list').replaceChildren()
  $('#page-ribbon').hidden = true
}

function draw(a) {
  const v = view
  Promise.resolve(v?.addAnnotation({ value: a.location, color: colorOf(a), style: a.style }))
    .then(r => { if (r && v === view) sectionOf.set(a.location, r.index) })
    .catch(e => console.warn('Could not draw highlight', e))
}

function onDraw({ detail: { draw: paint, annotation } }) {
  if (annotation.style === 'underline') paint(Overlayer.underline, { color: annotation.color, width: 3 })
  else paint(Overlayer.highlight, { color: annotation.color })
}

function onShow({ detail: { value, range } }) {
  const ann = byLoc.get(value)
  if (!ann || ann.kind !== 'highlight') return
  annotationTapped = true
  setTimeout(() => { annotationTapped = false }, 400)
  current = { kind: 'existing', ann, range }
  showPop(range)
}

/** Watch a newly loaded section for text selections. */
export function attachDoc(doc, index) {
  const check = () => {
    if (!view) return
    const sel = doc.getSelection()
    if (!sel || sel.isCollapsed || !sel.rangeCount) {
      if (current?.kind === 'new') hidePop()
      return
    }
    const range = sel.getRangeAt(0)
    const text = rangeText(range)
    if (!text) return
    current = { kind: 'new', index, range: range.cloneRange(), text }
    showPop(range)
  }
  doc.addEventListener('pointerup', () => setTimeout(check, 20))
  // Touch selection handles and keyboard selection don't end with pointerup.
  doc.addEventListener('selectionchange', debounce(check, isMobile ? 450 : 600))
}

// ---------- The popup ----------

function button(label, onclick, cls = 'act') {
  return h('button', { class: cls, onclick: e => { e.stopPropagation(); onclick() } }, label)
}

function showPop(range) {
  const pop = $('#sel-pop')
  const existing = current?.kind === 'existing' ? current.ann : null
  const swatches = Object.entries(HIGHLIGHT_COLORS).map(([key, c]) => {
    const b = button('', () => (existing ? update(existing, { color: key }) : create({ color: key })),
      `swatch${existing?.color === key ? ' active' : ''}`)
    b.style.background = c.color
    b.title = `Highlight: ${c.label}`
    b.setAttribute('aria-label', `Highlight in ${c.label.toLowerCase()}`)
    return b
  })
  const underline = button('U', () => existing
    ? update(existing, { style: existing.style === 'underline' ? 'highlight' : 'underline' })
    : create({ color: 'yellow', style: 'underline' }),
  `act underline${existing?.style === 'underline' ? ' active' : ''}`)
  underline.title = existing?.style === 'underline' ? 'Show as highlight' : 'Underline'
  underline.setAttribute('aria-label', underline.title)
  const text = existing ? existing.text : current.text
  const actions = [
    button(existing?.note ? 'Edit note' : 'Note', () => existing ? openNoteEditor(existing) : create({ color: 'yellow', withNote: true })),
    button('Copy', () => copy(text)),
  ]
  if (text.length <= 60 && text.split(' ').length <= 4) actions.push(button('Look up', () => { hidePop(); ctx.lookup(text) }))
  if (!existing) actions.push(button('Search', () => { hidePop(); ctx.searchFor(text) }))
  if (!existing && ctx.canReadAloud()) {
    const r = current.range
    actions.push(button('Read aloud', () => { hidePop(); ctx.readAloudFrom(r) }))
  }
  if (existing) actions.push(button('Delete', () => remove(existing), 'act danger'))
  pop.replaceChildren(...swatches, underline, h('span', { class: 'sep' }), ...actions)
  pop.hidden = false
  place(pop, range)
}

/** Put the popup next to a range inside a book page. */
function place(pop, range) {
  const stage = $('#reader-stage').getBoundingClientRect()
  const frame = range.startContainer?.ownerDocument?.defaultView?.frameElement
  const fr = frame?.getBoundingClientRect() ?? { left: stage.left, top: stage.top }
  const rects = [...range.getClientRects()].filter(r => r.width > 0 && r.height > 0)
  const first = rects[0] ?? range.getBoundingClientRect()
  const last = rects[rects.length - 1] ?? first
  const pw = pop.offsetWidth
  const ph = pop.offsetHeight
  const above = fr.top + first.top - stage.top - ph - 10
  const below = fr.top + last.bottom - stage.top + 12
  // On touch screens the system's own copy menu sits above a selection.
  let y = isMobile ? (below + ph < stage.height - 6 ? below : above) : (above > 6 ? above : below)
  y = Math.max(6, Math.min(y, stage.height - ph - 6))
  let x = fr.left + first.left + first.width / 2 - stage.left - pw / 2
  x = Math.max(6, Math.min(x, stage.width - pw - 6))
  pop.style.left = `${x}px`
  pop.style.top = `${y}px`
}

export function hidePop() {
  $('#sel-pop').hidden = true
  current = null
}

async function copy(text) {
  hidePop()
  try {
    await navigator.clipboard.writeText(text)
    toast('Copied')
  } catch {
    toast('Could not copy. Use your system’s copy command instead.')
  }
}

// ---------- Saving ----------

const chapterAt = (index, range) => {
  try { return view.getProgressOf(index, range)?.tocItem?.label?.trim() ?? '' } catch { return '' }
}

async function create({ color, style = 'highlight', withNote = false }) {
  const c = current
  const v = view
  const b = book
  if (!c || c.kind !== 'new' || !v) return
  hidePop()
  let location
  try {
    location = v.getCFI(c.index, c.range)
  } catch (e) {
    console.warn(e)
    toast('This part of the book can’t be highlighted.')
    return
  }
  try {
    const a = await api.saveAnnotation(b.id, {
      kind: 'highlight', location, color, style, text: c.text.slice(0, 4000), note: '',
      chapter: chapterAt(c.index, c.range), fraction: v.lastLocation?.fraction ?? null,
    })
    if (view !== v) return
    v.deselect()
    add(a)
    if (withNote) openNoteEditor(a)
  } catch (e) {
    toast(`Could not save the highlight: ${e}`)
  }
}

function add(a) {
  list.push(a)
  list.sort((x, y) => (x.fraction ?? 2) - (y.fraction ?? 2) || x.id - y.id)
  byLoc.set(a.location, a)
  if (a.kind === 'highlight') draw(a)
  renderList()
  updateBookmarkState()
}

async function update(a, patch) {
  hidePop()
  const v = view
  try {
    const saved = await api.saveAnnotation(book.id, { ...a, ...patch, id: a.id })
    if (view !== v) return
    Object.assign(a, saved)
    if (a.kind === 'highlight') draw(a)
    renderList()
    return a
  } catch (e) {
    toast(`Could not save: ${e}`)
  }
}

async function remove(a, { quiet = false } = {}) {
  hidePop()
  const v = view
  const b = book
  try {
    await api.deleteAnnotation(b.id, a.id)
  } catch (e) {
    toast(`Could not delete: ${e}`)
    return
  }
  if (view !== v) return
  list = list.filter(x => x !== a)
  if (![...list].some(x => x.location === a.location)) byLoc.delete(a.location)
  if (a.kind === 'highlight') v.deleteAnnotation({ value: a.location }).catch?.(() => {})
  renderList()
  updateBookmarkState()
  if (quiet) return
  const what = a.kind === 'bookmark' ? 'Bookmark' : a.note ? 'Highlight and note' : 'Highlight'
  toast(`${what} deleted`, 6000, {
    label: 'Undo',
    run: async () => {
      if (view !== v) return
      try {
        const { id, ...rest } = a
        add(await api.saveAnnotation(b.id, rest))
      } catch (e) {
        toast(`Could not restore it: ${e}`)
      }
    },
  })
}

// ---------- Notes ----------

let editing = null

function openNoteEditor(a) {
  hidePop()
  editing = a
  $('#note-quote').textContent = a.text
  $('#note-text').value = a.note ?? ''
  $('#note-dialog').hidden = false
  $('#note-text').focus()
}

export function closeNoteEditor() {
  editing = null
  $('#note-dialog').hidden = true
}

export const noteEditorOpen = () => !$('#note-dialog').hidden

async function saveNote() {
  const a = editing
  if (!a) return
  const note = $('#note-text').value.trim()
  closeNoteEditor()
  if (note !== (a.note ?? '')) await update(a, { note })
}

// ---------- Bookmarks ----------

function bookmarksHere() {
  const cfi = view?.lastLocation?.cfi
  if (!cfi || !CFI) return []
  let start, end
  try {
    start = CFI.collapse(cfi)
    end = CFI.collapse(cfi, true)
  } catch {
    return list.filter(a => a.kind === 'bookmark' && a.location === cfi)
  }
  return list.filter(a => {
    if (a.kind !== 'bookmark') return false
    try { return CFI.compare(a.location, start) >= 0 && CFI.compare(a.location, end) <= 0 } catch { return false }
  })
}

export function updateBookmarkState() {
  const on = !!view && bookmarksHere().length > 0
  $('#reader-bookmark-btn').setAttribute('aria-pressed', String(on))
  $('#reader-bookmark-btn').title = on ? 'Remove bookmark (B)' : 'Bookmark this page (B)'
  $('#page-ribbon').hidden = !on
}

export async function toggleBookmark() {
  const v = view
  const loc = v?.lastLocation
  if (!loc?.cfi) return
  const here = bookmarksHere()
  if (here.length) {
    for (const a of here) await remove(a, { quiet: true })
    toast('Bookmark removed')
    return
  }
  let location = loc.cfi
  try { location = CFI.collapse(loc.cfi) } catch {}
  const text = loc.range ? rangeText(loc.range).slice(0, 160) : ''

  try {
    const a = await api.saveAnnotation(book.id, {
      kind: 'bookmark', location, text, chapter: loc.tocItem?.label?.trim() ?? '', fraction: loc.fraction ?? null,
    })
    if (view === v) add(a)
  } catch (e) {
    toast(`Could not add the bookmark: ${e}`)
  }
}

const BLOCKS = 'p, div, h1, h2, h3, h4, h5, h6, li, blockquote, dd, dt, pre, section, td, th, br, hr'

/** Text of a range, with a space between blocks ("Chapter 1 It was…"). */
function rangeText(range) {
  try {
    const frag = range.cloneContents()
    for (const el of frag.querySelectorAll(BLOCKS)) el.after(' ')
    return frag.textContent.replace(/\s+/g, ' ').trim()
  } catch {
    return ''
  }
}

// ---------- The panel ----------

const dateFmt = new Intl.DateTimeFormat(undefined, { day: 'numeric', month: 'short', year: 'numeric' })
const when = iso => { try { return dateFmt.format(new Date(iso)) } catch { return '' } }

function renderList() {
  const out = $('#notes-list')
  if (!list.length) {
    out.replaceChildren(h('p', { class: 'notes-empty' },
      'Select text to highlight it or add a note. Press B, or the ribbon button, to bookmark a page.'))
    $('#notes-export').hidden = true
    return
  }
  $('#notes-export').hidden = false
  const nodes = []
  let chap = null
  for (const a of list) {
    if (a.chapter !== chap) {
      chap = a.chapter
      if (chap) nodes.push(h('div', { class: 'chap' }, chap))
    }
    const go = () => {
      view?.goTo(a.location)
      if (isMobile) ctx.closePanels()
    }
    const item = h('div', {
      class: `note-item ${a.kind}${a.style === 'underline' ? ' underline' : ''}`,
      tabindex: 0, role: 'button', onclick: go,
      onkeydown: e => { if (e.key === 'Enter') go() },
    },
    h('div', { class: 'q' }, a.kind === 'bookmark' ? (a.text ? `${a.text}…` : 'Bookmark') : a.text),
    a.note ? h('div', { class: 'n' }, a.note) : null,
    h('div', { class: 'meta' },
      h('span', { class: 'when' }, `${a.kind === 'bookmark' ? 'Bookmark' : 'Highlight'} · ${Math.round((a.fraction ?? 0) * 100)}% · ${when(a.created_at)}`),
      a.kind === 'highlight' ? h('button', { onclick: e => { e.stopPropagation(); openNoteEditor(a) } }, a.note ? 'Edit note' : 'Add note') : null,
      h('button', { class: 'del', onclick: e => { e.stopPropagation(); remove(a) } }, 'Delete')))
    item.style.setProperty('--c', a.kind === 'bookmark' ? 'var(--brass)' : colorOf(a))
    nodes.push(item)
  }
  out.replaceChildren(...nodes)
}

// ---------- Export ----------

export function toMarkdown(b, items) {
  const lines = [`# ${b.title}`]
  if (b.authors?.length) lines.push('', `by ${b.authors.join(', ')}`)
  lines.push('', `_Highlights, notes and bookmarks exported from Better Bookshelf on ${new Date().toLocaleDateString()}._`)
  let chap = null
  for (const a of items) {
    if (a.chapter !== chap) {
      chap = a.chapter
      lines.push('', `## ${chap || 'Untitled section'}`)
    }
    lines.push('')
    if (a.kind === 'bookmark') {
      lines.push(`- Bookmark (${Math.round((a.fraction ?? 0) * 100)}%)${a.text ? `: ${a.text}…` : ''}`)
      continue
    }
    lines.push(...a.text.split('\n').map(l => `> ${l}`))
    if (a.note) lines.push('', ...a.note.split('\n'))
  }
  return lines.join('\n') + '\n'
}

async function exportNotes() {
  if (!book || !list.length) return
  const md = toMarkdown(book, list)
  if (!isMobile) {
    try {
      const safe = book.title.replace(/[\\/:*?"<>|]+/g, ' ').trim().slice(0, 80) || 'Book'
      const path = await api.pickSavePath(`${safe} - notes.md`)
      if (!path) return
      await api.exportText(path.endsWith('.md') ? path : `${path}.md`, md)
      toast('Notes exported')
      return
    } catch (e) {
      console.warn('Export to file failed', e)
    }
  }
  try {
    await navigator.clipboard.writeText(md)
    toast('Your highlights and notes were copied as Markdown. Paste them anywhere.')
  } catch {
    toast('Could not export the notes.')
  }
}
