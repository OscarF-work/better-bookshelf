import { api } from './api.js'
import { $, h, toast, prefs, pct, debounce } from './util.js'

const DEFAULTS = {
  theme: 'light', font: '', size: 18, lineHeight: 1.5, width: 720, margin: 48,
  justify: true, hyphenate: true, scrolled: false, spread: true,
}
const THEMES = {
  light: { bg: '#fbfaf7', fg: '#1d1d1f', link: '#b45309' },
  sepia: { bg: '#f4ecd8', fg: '#3b2f22', link: '#9a3412' },
  dark: { bg: '#1f2125', fg: '#d6d6d6', link: '#fdba74' },
  black: { bg: '#000000', fg: '#c8c8c8', link: '#fdba74' },
}

let view = null
let book = null
let onClose = () => {}
let settings = { ...DEFAULTS, ...prefs.get('reader', {}) }
let saveTimer

const bookCSS = s => {
  const t = THEMES[s.theme]
  return `
  html { color-scheme: ${s.theme === 'light' || s.theme === 'sepia' ? 'light' : 'dark'}; }
  html, body { background: ${t.bg} !important; color: ${t.fg} !important; }
  body { font-size: ${s.size}px !important; ${s.font ? `font-family: ${s.font} !important;` : ''} }
  ${s.font ? `p, div, span, li, blockquote { font-family: inherit !important; }` : ''}
  p, li, blockquote, dd {
    line-height: ${s.lineHeight} !important;
    text-align: ${s.justify ? 'justify' : 'start'};
    hyphens: ${s.hyphenate ? 'auto' : 'manual'};
    -webkit-hyphens: ${s.hyphenate ? 'auto' : 'manual'};
    widows: 2; orphans: 2;
  }
  [align="center"] { text-align: center; } [align="right"] { text-align: right; }
  a:link, a:visited { color: ${t.link}; }
  img, svg { max-width: 100%; height: auto; }
  pre { white-space: pre-wrap !important; }
  ${s.theme === 'dark' || s.theme === 'black' ? 'img { filter: brightness(.9); }' : ''}
  `
}

function applySettings() {
  const root = $('#reader-view')
  root.dataset.theme = settings.theme
  root.classList.toggle('scrolled', settings.scrolled)
  prefs.set('reader', settings)
  if (!view?.renderer) return
  const r = view.renderer
  r.setAttribute('flow', settings.scrolled ? 'scrolled' : 'paginated')
  r.setAttribute('max-inline-size', `${settings.width}px`)
  r.setAttribute('margin', `${settings.margin}px`)
  r.setAttribute('gap', '6%')
  r.setAttribute('max-column-count', settings.spread ? 2 : 1)
  r.setStyles?.(bookCSS(settings))
}

function syncSettingsUI() {
  $('#set-font').value = settings.font
  $('#set-size').value = settings.size
  $('#size-val').textContent = `${settings.size}px`
  $('#set-lh').value = settings.lineHeight
  $('#lh-val').textContent = Number(settings.lineHeight).toFixed(2)
  $('#set-width').value = settings.width
  $('#width-val').textContent = `${settings.width}px`
  $('#set-margin').value = settings.margin
  $('#margin-val').textContent = `${settings.margin}px`
  $('#set-justify').checked = settings.justify
  $('#set-hyphen').checked = settings.hyphenate
  $('#set-scrolled').checked = settings.scrolled
  $('#set-spread').checked = settings.spread
  for (const b of $('#theme-seg').children) b.classList.toggle('active', b.dataset.theme === settings.theme)
}

const set = (k, v) => { settings[k] = v; syncSettingsUI(); applySettings() }

export function initReader({ close }) {
  onClose = close
  $('#reader-back').onclick = closeBook
  $('#zone-prev').onclick = () => view?.goLeft()
  $('#zone-next').onclick = () => view?.goRight()
  $('#reader-toc-btn').onclick = () => togglePanel('#toc-panel')
  $('#reader-settings-btn').onclick = () => togglePanel('#settings-panel')
  $('#reader-search-btn').onclick = () => { togglePanel('#search-panel'); $('#reader-search').focus() }
  $('#reader-progress').addEventListener('input', e => view?.goToFraction(parseFloat(e.target.value)))
  $('#theme-seg').onclick = e => e.target.dataset.theme && set('theme', e.target.dataset.theme)
  $('#set-font').onchange = e => set('font', e.target.value)
  $('#set-size').oninput = e => set('size', +e.target.value)
  $('#set-lh').oninput = e => set('lineHeight', +e.target.value)
  $('#set-width').oninput = e => set('width', +e.target.value)
  $('#set-margin').oninput = e => set('margin', +e.target.value)
  $('#set-justify').onchange = e => set('justify', e.target.checked)
  $('#set-hyphen').onchange = e => set('hyphenate', e.target.checked)
  $('#set-scrolled').onchange = e => set('scrolled', e.target.checked)
  $('#set-spread').onchange = e => set('spread', e.target.checked)
  $('#reader-search').addEventListener('input', debounce(e => runSearch(e.target.value), 350))
  document.addEventListener('keydown', onKey)
  syncSettingsUI()
}

function togglePanel(sel) {
  for (const p of ['#toc-panel', '#settings-panel', '#search-panel'])
    $(p).hidden = p === sel ? !$(p).hidden : true
}

function onKey(e) {
  if ($('#reader-view').hidden || e.target.matches('input, textarea, select')) return
  handleKey(e.key, e)
}

function handleKey(k, e) {
  if (['ArrowLeft', 'PageUp', 'h'].includes(k)) view?.goLeft()
  else if (['ArrowRight', 'PageDown', ' ', 'l'].includes(k)) view?.goRight()
  else if (k === 'Escape') {
    const open = ['#toc-panel', '#settings-panel', '#search-panel'].some(p => !$(p).hidden)
    if (open) togglePanel(null)
    else closeBook()
  } else if (k === 't') togglePanel('#toc-panel')
  else return
  e?.preventDefault?.()
}

/** Wrap plain text as a minimal FB2 document so the reader can paginate it. */
function textToFb2(text, title) {
  const esc = s => s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;')
  const paras = text.replace(/\r\n?/g, '\n').split(/\n\s*\n/).map(p => p.trim()).filter(Boolean)
  const body = paras.map(p => `<p>${esc(p).replace(/\n/g, ' ')}</p>`).join('\n')
  return `<?xml version="1.0" encoding="utf-8"?>
<FictionBook xmlns="http://www.gribuser.ru/xml/fictionbook/2.0"><description><title-info>
<book-title>${esc(title)}</book-title></title-info></description><body><section>${body}</section></body></FictionBook>`
}

async function loadFile(b) {
  const res = await fetch(api.fileUrl(b.path))
  if (!res.ok) throw new Error(`could not read file (${res.status})`)
  const blob = await res.blob()
  const name = b.path.split(/[\\/]/).pop()
  if (b.format === 'txt') {
    const text = new TextDecoder().decode(await blob.arrayBuffer())
    return new File([textToFb2(text, b.title)], name.replace(/\.\w+$/, '.fb2'), { type: 'application/x-fictionbook+xml' })
  }
  return new File([blob], name)
}

// Incremented on every open and close; a load that finishes after the
// generation moved on belongs to a book the user has left and is discarded.
let loadGen = 0

/** Save the current view's position (for the book it belongs to) and tear it down. */
async function disposeView() {
  clearTimeout(saveTimer)
  const v = view
  const id = v?.bookId
  view = null
  book = null
  if (!v) return
  const loc = v.lastLocation
  v.close?.()
  v.remove()
  if (id != null && loc) {
    await api.setProgress(id, { location: loc.cfi ?? String(loc.fraction), fraction: loc.fraction ?? 0 }).catch(() => {})
  }
}

function resetSearch() {
  searchRun++
  try { view?.clearSearch() } catch {}
  $('#reader-search').value = ''
  $('#search-results').replaceChildren()
}

/**
 * Open a book in the reader. Resolves to true when opened, false when it could
 * not be opened, and null when the load was superseded (Back, or another book).
 */
export async function openBook(b) {
  if (b.format === 'cbr') {
    toast('CBR (RAR) comics can be stored but not opened yet. Convert to CBZ to read.')
    return false
  }
  const token = ++loadGen
  const stale = () => token !== loadGen
  resetSearch()
  await disposeView()
  if (stale()) return null
  try {
    await import('../vendor/foliate-js/view.js')
  } catch {
    if (stale()) return null
    toast('The reader engine is not installed (ui/vendor/foliate-js). See README.')
    return false
  }
  if (stale()) return null
  book = b
  $('#reader-title').textContent = b.title
  $('#reader-percent').textContent = pct(b.progress?.fraction)
  $('#reader-progress').value = b.progress?.fraction ?? 0
  $('#reader-chapter').textContent = ''
  $('#toc').replaceChildren()
  const container = $('#reader-container')
  container.replaceChildren()
  const v = document.createElement('foliate-view')
  v.bookId = b.id
  view = v
  container.append(v)
  const discard = () => {
    if (view === v) { view = null; book = null }
    v.close?.()
    v.remove()
    return null
  }
  try {
    await v.open(await loadFile(b))
  } catch (e) {
    if (stale()) return discard()
    toast(`Could not open this book: ${e.message ?? e}`)
    discard()
    return false
  }
  if (stale()) return discard()
  v.addEventListener('relocate', e => onRelocate(e, v))
  v.addEventListener('load', ({ detail: { doc } }) => {
    doc.addEventListener('keydown', e => handleKey(e.key, e))
  })
  applySettings()
  renderToc(v)
  try {
    await v.init({ lastLocation: b.progress?.location, showTextStart: !b.progress })
  } catch (e) {
    if (stale()) return discard()
    // A stale or invalid saved location must not leave a blank reader.
    console.warn('Could not restore reading position', e)
    try { await v.goToFraction(b.progress?.fraction ?? 0) } catch { await v.renderer?.next?.() }
  }
  if (stale()) return discard()
  api.markOpened(b.id).catch(() => {})
  return true
}

function onRelocate({ detail }, v) {
  // Events from a view that has been replaced or closed must not touch the UI
  // or write progress.
  if (v !== view) return
  const id = v.bookId
  const { fraction, tocItem, cfi } = detail
  $('#reader-progress').value = fraction
  $('#reader-percent').textContent = pct(fraction)
  $('#reader-chapter').textContent = tocItem?.label ?? ''
  for (const a of $('#toc').querySelectorAll('a')) a.classList.toggle('current', a.dataset.href === tocItem?.href)
  // Save progress, at most every 800 ms, always to the book this view shows.
  clearTimeout(saveTimer)
  const location = cfi ?? String(fraction)
  saveTimer = setTimeout(() => {
    api.setProgress(id, { location, fraction }).catch(() => {})
  }, 800)
}

function renderToc(v) {
  const toc = v.book.toc ?? []
  const build = items => items.map(item => h('div', {},
    h('a', { href: '#', 'data-href': item.href, onclick: e => { e.preventDefault(); v.goTo(item.href); togglePanel(null) } }, item.label?.trim() || '—'),
    item.subitems?.length ? h('div', { class: 'sub' }, build(item.subitems)) : null))
  $('#toc').replaceChildren(...(toc.length ? build(toc) : [h('p', { style: { color: 'var(--graphite)' } }, 'No table of contents')]))
}

let searchRun = 0
async function runSearch(query) {
  const out = $('#search-results')
  const run = ++searchRun
  const v = view
  try { v?.clearSearch() } catch {}
  out.replaceChildren()
  if (!query.trim() || !v) return
  out.append(h('p', { style: { color: 'var(--graphite)' } }, 'Searching…'))
  let count = 0
  try {
    for await (const r of v.search({ query })) {
      if (run !== searchRun || v !== view) return
      if (r === 'done') break
      if (!r.subitems) continue
      if (count === 0) out.replaceChildren()
      for (const { cfi, excerpt } of r.subitems) {
        count++
        out.append(h('div', { class: 'hit', onclick: () => v.goTo(cfi) },
          excerpt.pre, h('mark', {}, excerpt.match), excerpt.post))
      }
    }
  } catch (e) {
    if (run !== searchRun || v !== view) return
    console.warn('Search failed', e)
  }
  if (run === searchRun && v === view && count === 0) out.replaceChildren(h('p', { style: { color: 'var(--graphite)' } }, 'No matches'))
}

export async function closeBook() {
  const token = ++loadGen // discard any open still in flight
  resetSearch()
  togglePanel(null)
  await disposeView()
  // Another book may have been opened while progress was being saved.
  if (token === loadGen) onClose()
}
