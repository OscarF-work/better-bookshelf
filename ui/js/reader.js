import { api, isMobile } from './api.js'
import { $, h, toast, prefs, pct, debounce } from './util.js'
import { THEMES, THEME_ORDER, FONTS, resolveTheme, bookCSS, contrast } from './reader-themes.js'
import * as notes from './reader-notes.js'
import * as tts from './reader-tts.js'
import { initLookup, lookUp } from './reader-lookup.js'

const DEFAULTS = {
  theme: 'light', autoTheme: false, dayTheme: 'light', nightTheme: 'dark',
  customBg: '#f6f0e4', customFg: '#2a2520',
  font: '', size: 18, lineHeight: 1.5, paraSpacing: 0, letterSpacing: 0, wordSpacing: 0,
  width: 720, margin: 48, justify: true, hyphenate: true, bolder: false, scrolled: false, spread: true,
}
const PANELS = ['#toc-panel', '#settings-panel', '#search-panel', '#notes-panel', '#lookup-panel']
const INFO_MODES = ['percent', 'chapter', 'book', 'page', 'clock']

let view = null
let book = null
let onClose = () => {}
let settings = { ...DEFAULTS, ...prefs.get('reader', {}) }
let saveTimer
let footnoteView = null
let footnoteHref = null
let lastDetail = null
let infoMode = prefs.get('readerInfo', 'percent')
let clockTimer
let jumpedFrom = null // where a jump landed, for the Back chip
const systemDark = matchMedia('(prefers-color-scheme: dark)')

const theme = () => resolveTheme(settings, systemDark.matches)

// ---------- Appearance ----------

function applySettings() {
  const root = $('#reader-view')
  const t = theme()
  root.dataset.theme = t.key
  root.style.setProperty('--r-bg', t.bg)
  root.style.setProperty('--r-fg', t.fg)
  root.style.colorScheme = t.dark ? 'dark' : 'light'
  root.classList.toggle('scrolled', settings.scrolled)
  prefs.set('reader', settings)
  const css = bookCSS(settings, t)
  if (footnoteView?.renderer) footnoteView.renderer.setStyles?.(css)
  if (!view?.renderer) return
  view.style.setProperty('--overlayer-highlight-opacity', t.dark ? '.42' : '.32')
  const r = view.renderer
  r.setAttribute('flow', settings.scrolled ? 'scrolled' : 'paginated')
  r.setAttribute('max-inline-size', `${settings.width}px`)
  r.setAttribute('margin', `${settings.margin}px`)
  r.setAttribute('gap', '6%')
  r.setAttribute('max-column-count', settings.spread ? 2 : 1)
  r.setStyles?.(css)
}
// Sliders re-lay out the whole book, so they apply once dragging pauses.
const applySoon = debounce(applySettings, 160)

function buildSettingsUI() {
  $('#theme-grid').replaceChildren(...THEME_ORDER.map(key => {
    const t = key === 'custom' ? null : THEMES[key]
    const b = h('button', {
      'data-theme': key, role: 'radio', class: key === 'custom' ? 'custom' : '',
      onclick: () => {
        if (settings.autoTheme) set(systemDark.matches ? 'nightTheme' : 'dayTheme', key)
        else set('theme', key)
      },
    }, h('span', { class: 'aa' }, 'Aa'), h('span', { class: 'nm' }, t?.label ?? 'Custom'))
    if (t) Object.assign(b.style, { background: t.bg, color: t.fg })
    return b
  }))
  const opts = () => THEME_ORDER.map(k => h('option', { value: k }, THEMES[k]?.label ?? 'Custom'))
  $('#set-day-theme').replaceChildren(...opts())
  $('#set-night-theme').replaceChildren(...opts())
  const fonts = [...FONTS]
  if (settings.font && !fonts.some(([v]) => v === settings.font)) fonts.push([settings.font, 'Your earlier font'])
  $('#set-font').replaceChildren(...fonts.map(([v, label]) => h('option', { value: v }, label)))
}

function syncSettingsUI() {
  const t = theme()
  $('#set-font').value = settings.font
  $('#set-size').value = settings.size
  $('#size-val').textContent = `${settings.size}px`
  $('#set-lh').value = settings.lineHeight
  $('#lh-val').textContent = Number(settings.lineHeight).toFixed(2)
  $('#set-para').value = settings.paraSpacing
  $('#para-val').textContent = settings.paraSpacing ? `${Number(settings.paraSpacing).toFixed(1)} em` : 'Publisher'
  $('#set-letter').value = settings.letterSpacing
  $('#letter-val').textContent = settings.letterSpacing ? `${Number(settings.letterSpacing).toFixed(2)} em` : 'Normal'
  $('#set-word').value = settings.wordSpacing
  $('#word-val').textContent = settings.wordSpacing ? `${Number(settings.wordSpacing).toFixed(2)} em` : 'Normal'
  $('#set-word').disabled = settings.justify
  $('#set-word').title = settings.justify ? 'Turn off Justify text to change word spacing' : ''
  $('#set-width').value = settings.width
  $('#width-val').textContent = `${settings.width}px`
  $('#set-margin').value = settings.margin
  $('#margin-val').textContent = `${settings.margin}px`
  $('#set-justify').checked = settings.justify
  $('#set-hyphen').checked = settings.hyphenate
  $('#set-bolder').checked = settings.bolder
  $('#set-scrolled').checked = settings.scrolled
  $('#set-spread').checked = settings.spread
  $('#set-auto').checked = settings.autoTheme
  $('#auto-themes').hidden = !settings.autoTheme
  $('#set-day-theme').value = settings.dayTheme
  $('#set-night-theme').value = settings.nightTheme
  for (const b of $('#theme-grid').children) {
    const on = b.dataset.theme === t.key
    b.classList.toggle('active', on)
    b.setAttribute('aria-checked', String(on))
  }
  $('#custom-colors').hidden = t.key !== 'custom'
  $('#set-custom-bg').value = t.key === 'custom' ? t.bg : settings.customBg
  $('#set-custom-fg').value = t.key === 'custom' ? t.fg : settings.customFg
  const ratio = contrast(settings.customBg, settings.customFg)
  const c = $('#custom-contrast')
  c.textContent = ratio < 4.5
    ? `Contrast ${ratio.toFixed(1)}:1 is low and may be hard to read. Aim for 7:1 or more.`
    : `Contrast ${ratio.toFixed(1)}:1`
  c.classList.toggle('warn', ratio < 4.5)
}

const set = (k, v, { lazy = false } = {}) => {
  settings[k] = v
  syncSettingsUI()
  if (lazy) applySoon()
  else applySettings()
}

// ---------- Setup ----------

export function initReader({ close }) {
  onClose = close
  buildSettingsUI()
  const ctx = {
    get view() { return view },
    get book() { return book },
    closePanels: () => togglePanel(null),
    openPanel: sel => togglePanel(sel, true),
    searchFor,
    lookup: lookUp,
    canReadAloud: () => tts.available(),
    readAloudFrom: range => tts.start(range),
  }
  notes.initNotes(ctx)
  tts.initTTS(ctx)
  initLookup(ctx)

  $('#reader-back').onclick = closeBook
  $('#zone-prev').onclick = () => view?.goLeft()
  $('#zone-next').onclick = () => view?.goRight()
  $('#reader-toc-btn').onclick = () => togglePanel('#toc-panel')
  for (const b of document.querySelectorAll('[data-close-panel]')) b.onclick = () => togglePanel(null)
  $('#help-x').onclick = () => toggleHelp()
  $('#reader-notes-btn').onclick = () => togglePanel('#notes-panel')
  $('#reader-bookmark-btn').onclick = () => notes.toggleBookmark()
  $('#reader-settings-btn').onclick = () => togglePanel('#settings-panel')
  $('#reader-search-btn').onclick = openSearch
  $('#reader-help-btn').onclick = toggleHelp
  $('#help-close').onclick = toggleHelp
  $('#help-dialog').addEventListener('click', e => { if (e.target.id === 'help-dialog') toggleHelp() })
  $('#reader-progress').addEventListener('input', e => view?.goToFraction(parseFloat(e.target.value)))
  $('#reader-info').onclick = () => {
    infoMode = INFO_MODES[(INFO_MODES.indexOf(infoMode) + 1) % INFO_MODES.length]
    prefs.set('readerInfo', infoMode)
    renderInfo()
  }
  $('#back-chip').onclick = () => { view?.history.back(); $('#back-chip').hidden = true }
  $('#fn-close').onclick = closeFootnote
  $('#fn-go').onclick = () => { const href = footnoteHref; closeFootnote(); if (href) view?.goTo(href) }

  $('#set-auto').onchange = e => {
    // Start from the theme in use, so turning this on changes nothing until night.
    if (e.target.checked && !settings.autoTheme) {
      const cur = settings.theme
      if (THEMES[cur]?.dark) settings.nightTheme = cur
      else settings.dayTheme = cur
    }
    set('autoTheme', e.target.checked)
  }
  $('#set-day-theme').onchange = e => set('dayTheme', e.target.value)
  $('#set-night-theme').onchange = e => set('nightTheme', e.target.value)
  $('#set-custom-bg').oninput = e => set('customBg', e.target.value, { lazy: true })
  $('#set-custom-fg').oninput = e => set('customFg', e.target.value, { lazy: true })
  $('#set-font').onchange = e => set('font', e.target.value)
  $('#set-size').oninput = e => set('size', +e.target.value, { lazy: true })
  $('#set-lh').oninput = e => set('lineHeight', +e.target.value, { lazy: true })
  $('#set-para').oninput = e => set('paraSpacing', +e.target.value, { lazy: true })
  $('#set-letter').oninput = e => set('letterSpacing', +e.target.value, { lazy: true })
  $('#set-word').oninput = e => set('wordSpacing', +e.target.value, { lazy: true })
  $('#set-width').oninput = e => set('width', +e.target.value, { lazy: true })
  $('#set-margin').oninput = e => set('margin', +e.target.value, { lazy: true })
  $('#set-justify').onchange = e => set('justify', e.target.checked)
  $('#set-hyphen').onchange = e => set('hyphenate', e.target.checked)
  $('#set-bolder').onchange = e => set('bolder', e.target.checked)
  $('#set-scrolled').onchange = e => set('scrolled', e.target.checked)
  $('#set-spread').onchange = e => set('spread', e.target.checked)
  $('#set-reset').onclick = () => {
    settings = { ...DEFAULTS }
    buildSettingsUI()
    syncSettingsUI()
    applySettings()
  }
  systemDark.addEventListener?.('change', () => {
    if (!settings.autoTheme) return
    syncSettingsUI()
    applySettings()
  })
  $('#reader-search').addEventListener('input', debounce(e => runSearch(e.target.value), 350))
  document.addEventListener('keydown', onKey)
  syncSettingsUI()
}

function togglePanel(sel, forceOpen = false) {
  for (const p of PANELS) $(p).hidden = p === sel ? (forceOpen ? false : !$(p).hidden) : true
  notes.hidePop()
}

const panelOpen = () => PANELS.some(p => !$(p).hidden)

function openSearch() {
  togglePanel('#search-panel', true)
  $('#reader-search').focus()
  $('#reader-search').select()
}

function searchFor(text) {
  togglePanel('#search-panel', true)
  $('#reader-search').value = text
  runSearch(text)
}

function toggleHelp() {
  $('#help-dialog').hidden = !$('#help-dialog').hidden
  if (!$('#help-dialog').hidden) $('#help-close').focus()
}

function toggleImmersive(force) {
  const root = $('#reader-view')
  const on = force ?? !root.classList.contains('immersive')
  root.classList.toggle('immersive', on)
}

function onKey(e) {
  if ($('#reader-view').hidden) return
  // Typing in a field or moving a slider keeps its keys, but Esc still closes
  // the popup or panel the control is in.
  if (e.target.matches('input, textarea, select') && e.key !== 'Escape') return
  if (e.key === 'Escape' && e.target.matches('input, textarea, select')) e.target.blur()
  handleKey(e.key, e)
}

function handleKey(k, e) {
  const mod = e?.ctrlKey || e?.metaKey
  if (notes.noteEditorOpen()) {
    if (k === 'Escape') { e?.preventDefault?.(); notes.closeNoteEditor() }
    return
  }
  if (k === 'Escape') {
    if (!$('#help-dialog').hidden) toggleHelp()
    else if (!$('#sel-pop').hidden) notes.hidePop()
    else if (!$('#footnote-pop').hidden) closeFootnote()
    else if (panelOpen()) togglePanel(null)
    else if ($('#reader-view').classList.contains('immersive')) toggleImmersive(false)
    else closeBook()
  } else if (e?.altKey && k === 'ArrowLeft') view?.history.back()
  else if (e?.altKey && k === 'ArrowRight') view?.history.forward()
  else if (mod && k.toLowerCase() === 'b') notes.toggleBookmark()
  else if (mod && k.toLowerCase() === 'f') openSearch()
  else if (k === 'F11') api.toggleFullscreen().catch(() => {})
  else if (mod || e?.altKey) return
  else if (['ArrowLeft', 'PageUp', 'h'].includes(k)) view?.goLeft()
  else if (['ArrowRight', 'PageDown', ' ', 'l'].includes(k)) view?.goRight()
  else if (k === 't') togglePanel('#toc-panel')
  else if (k === 'n') togglePanel('#notes-panel')
  else if (k === 'b') notes.toggleBookmark()
  else if (k === '/') openSearch()
  else if (k === 'r') tts.toggle()
  else if (k === 'i') toggleImmersive()
  else if (k === 'f') { if (!isMobile) api.toggleFullscreen().catch(() => {}) }
  else if (k === '?') toggleHelp()
  else return
  e?.preventDefault?.()
}

/** A click or tap inside the page that nothing else claimed. */
function onPageClick(e, doc) {
  if (e.defaultPrevented || e.button !== 0) return
  if (e.target.closest?.('a[href]')) return
  const sel = doc.getSelection()
  if (sel && !sel.isCollapsed) return
  setTimeout(() => {
    if (notes.consumeAnnotationTap()) return
    if (!$('#sel-pop').hidden) { notes.hidePop(); return }
    if (!$('#footnote-pop').hidden) { closeFootnote(); return }
    if (panelOpen()) { togglePanel(null); return }
    toggleImmersive()
  }, 30)
}

// ---------- Opening books ----------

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
  tts.stop()
  closeFootnote()
  notes.detach()
  const v = view
  const id = v?.bookId
  view = null
  book = null
  lastDetail = null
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

/** Id of the book open in the reader, if any. */
export const currentBookId = () => view?.bookId ?? null

/** Jump the open book to a location another device saved. */
export async function goToLocation(location, fraction) {
  const v = view
  if (!v) return
  try { await v.goTo(location) } catch { try { await v.goToFraction(fraction ?? 0) } catch {} }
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
  toggleImmersive(false)
  $('#back-chip').hidden = true
  $('#reader-title').textContent = b.title
  $('#reader-info').textContent = pct(b.progress?.fraction)
  $('#reader-progress').value = b.progress?.fraction ?? 0
  $('#reader-chapter').textContent = ''
  $('#progress-ticks').replaceChildren()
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
  v.addEventListener('load', ({ detail: { doc, index } }) => {
    doc.addEventListener('keydown', e => handleKey(e.key, e))
    doc.addEventListener('click', e => onPageClick(e, doc))
    notes.attachDoc(doc, index)
  })
  v.history.addEventListener('index-change', () => {
    if (view !== v) return
    jumpedFrom = null // set by the next relocate, which is where the jump landed
    $('#back-chip').hidden = !v.history.canGoBack
  })
  setupFootnotes(v)
  applySettings()
  renderToc(v)
  const restored = notes.attach(v, b)
  try {
    await v.init({ lastLocation: b.progress?.location, showTextStart: !b.progress })
  } catch (e) {
    if (stale()) return discard()
    // A stale or invalid saved location must not leave a blank reader.
    console.warn('Could not restore reading position', e)
    try { await v.goToFraction(b.progress?.fraction ?? 0) } catch { await v.renderer?.next?.() }
  }
  if (stale()) return discard()
  // Opening the book is not a jump the reader would want to go back from.
  $('#back-chip').hidden = true
  await restored
  if (stale()) return discard()
  renderTicks(v)
  api.markOpened(b.id).catch(() => {})
  return true
}

function onRelocate({ detail }, v) {
  // Events from a view that has been replaced or closed must not touch the UI
  // or write progress.
  if (v !== view) return
  const id = v.bookId
  const { fraction, tocItem, cfi } = detail
  lastDetail = detail
  $('#reader-progress').value = fraction
  $('#reader-chapter').textContent = tocItem?.label ?? ''
  renderInfo()
  notes.updateBookmarkState()
  notes.hidePop()
  for (const a of $('#toc').querySelectorAll('a')) a.classList.toggle('current', a.dataset.href === tocItem?.href)
  // The Back chip stays while reading near where a jump landed, then gets out
  // of the way once the reader moves on to another chapter or well past it.
  if (!$('#back-chip').hidden) {
    if (!jumpedFrom) jumpedFrom = { section: detail.section?.current, fraction }
    else if (detail.section?.current !== jumpedFrom.section || Math.abs(fraction - jumpedFrom.fraction) > 0.03)
      $('#back-chip').hidden = true
  }
  // Save progress, at most every 800 ms, always to the book this view shows.
  clearTimeout(saveTimer)
  const location = cfi ?? String(fraction)
  saveTimer = setTimeout(() => {
    api.setProgress(id, { location, fraction }).catch(() => {})
  }, 800)
}

// ---------- Footer ----------

const minutes = m => {
  if (m == null || !isFinite(m)) return null
  if (m < 1) return 'Less than a minute'
  if (m < 60) return `${Math.round(m)} min`
  const hrs = Math.floor(m / 60)
  const rest = Math.round(m % 60)
  return rest ? `${hrs} h ${rest} min` : `${hrs} h`
}

function infoText(d) {
  switch (infoMode) {
    case 'chapter': { const t = minutes(d?.time?.section); return t ? `${t} left in chapter` : null }
    case 'book': { const t = minutes(d?.time?.total); return t ? `${t} left in book` : null }
    case 'page':
      if (d?.pageItem?.label) return `Page ${d.pageItem.label}`
      if (d?.location?.total) return `Location ${d.location.current + 1} of ${d.location.total}`
      return null
    case 'clock': return new Intl.DateTimeFormat(undefined, { hour: 'numeric', minute: '2-digit' }).format(new Date())
    default: return null
  }
}

function renderInfo() {
  const el = $('#reader-info')
  el.textContent = infoText(lastDetail) ?? pct(lastDetail?.fraction ?? book?.progress?.fraction)
  el.title = {
    percent: 'Percent read. Tap for time left in chapter',
    chapter: 'Estimated from typical reading speed. Tap for time left in book',
    book: 'Estimated from typical reading speed. Tap for page',
    page: 'Tap for the clock',
    clock: 'Tap for percent read',
  }[infoMode] ?? ''
  clearInterval(clockTimer)
  if (infoMode === 'clock') clockTimer = setInterval(renderInfo, 20_000)
}

/** Marks on the progress bar where each top-level chapter starts. */
async function renderTicks(v) {
  const fractions = v.getSectionFractions?.() ?? []
  const toc = v.book.toc ?? []
  if (!fractions.length || !toc.length || toc.length > 120) return
  const seen = new Set()
  const ticks = []
  for (const item of toc) {
    if (!item.href) continue
    try {
      const r = await v.resolveNavigation(item.href)
      const i = r?.index
      if (i == null || seen.has(i)) continue
      seen.add(i)
      const f = fractions[i]
      if (f > 0.005 && f < 0.995) ticks.push(f)
    } catch {}
  }
  if (view !== v) return
  $('#progress-ticks').replaceChildren(...ticks.map(f => {
    const i = h('i')
    i.style.left = `${(f * 100).toFixed(3)}%`
    return i
  }))
}

// ---------- Footnotes ----------

async function setupFootnotes(v) {
  let FootnoteHandler
  try {
    ({ FootnoteHandler } = await import('../vendor/foliate-js/footnotes.js'))
  } catch {
    return
  }
  const fh = new FootnoteHandler()
  fh.addEventListener('before-render', ({ detail: { view: fv } }) => {
    if (view !== v) return
    closeFootnote()
    footnoteView = fv
    const pop = $('#footnote-pop')
    $('#fn-type').textContent = 'Note'
    $('#fn-body').style.height = ''
    pop.hidden = false
    $('#fn-body').replaceChildren(fv)
    fv.renderer.setAttribute('flow', 'scrolled')
    fv.renderer.setAttribute('margin', '0px')
    fv.renderer.setAttribute('gap', '4%')
    fv.renderer.setStyles?.(bookCSS({ ...settings, size: Math.max(14, settings.size - 2) }, theme()))
  })
  fh.addEventListener('render', ({ detail: { view: fv, href, type } }) => {
    if (footnoteView !== fv) return
    footnoteHref = href
    $('#fn-type').textContent = type ?? 'Note'
    // Fit the card to short notes; long ones scroll.
    setTimeout(() => {
      if (footnoteView !== fv) return
      const doc = fv.renderer?.getContents?.()[0]?.doc
      const hgt = doc?.body?.scrollHeight
      if (hgt) $('#fn-body').style.height = `${Math.min(hgt + 24, Math.round(innerHeight * 0.34))}px`
    }, 60)
  })
  v.addEventListener('link', e => {
    if (view !== v) return
    notes.hidePop()
    try {
      fh.handle(v.book, e)?.catch(err => {
        console.warn('Footnote failed, following the link', err)
        closeFootnote()
        v.goTo(e.detail.href)
      })
    } catch (err) {
      console.warn(err)
    }
  })
}

function closeFootnote() {
  const fv = footnoteView
  footnoteView = null
  footnoteHref = null
  $('#footnote-pop').hidden = true
  if (fv) {
    try { fv.close?.() } catch {}
    fv.remove()
  }
}

// ---------- Contents and search ----------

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
        out.append(h('div', { class: 'hit', onclick: () => { v.goTo(cfi); if (isMobile) togglePanel(null) } },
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
  $('#help-dialog').hidden = true
  toggleImmersive(false)
  clearInterval(clockTimer)
  await disposeView()
  // Another book may have been opened while progress was being saved.
  if (token === loadGen) onClose()
}
