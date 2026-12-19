// Settings: a panel that slides in from the right, opened from the sidebar
// (or Ctrl/⌘+,). For now it holds the bookshelf's look: a colour theme and
// the fonts for titles and for the interface. Themes only change colours; the
// layout is the same in all of them. The reader keeps its own themes under Aa.
//
// Themes are applied as CSS custom properties on <html>, so every part of the
// library that already uses var(--paper), var(--cloth)… follows along.
import { $, h, prefs } from './util.js'
import { icon, closeButton, closeMenu } from './menu.js'

// Every theme sets the same variables. The sidebar ("cloth") stays dark in
// all of them, because shelf colours are chosen to read on a dark spine.
const LIGHT_LIFT = {
  lift: '0 1px 1px rgb(20 30 25 / .08), 0 6px 16px -6px rgb(20 30 25 / .28)',
  'lift-hover': '0 2px 2px rgb(20 30 25 / .1), 0 14px 26px -10px rgb(20 30 25 / .38)',
}
const DARK_LIFT = {
  lift: '0 1px 1px rgb(0 0 0 / .35), 0 8px 18px -6px rgb(0 0 0 / .6)',
  'lift-hover': '0 2px 2px rgb(0 0 0 / .4), 0 16px 28px -10px rgb(0 0 0 / .7)',
}

export const THEMES = [
  {
    id: 'bookcloth', name: 'Bookcloth', note: 'Green cloth, cool paper', dark: false,
    c: { paper: '#f3f4f1', surface: '#fbfbfa', sunken: '#e9ebe7', ink: '#1c2321', graphite: '#616b66', rule: '#d9ddd8',
      cloth: '#23443b', 'cloth-ink': '#e7eee9', 'cloth-dim': '#9fb5ab', brass: '#a4793a', 'brass-ink': '#6e4f1f', 'brass-soft': '#efe5d4', oxblood: '#8e2f2f' },
  },
  {
    id: 'oxford', name: 'Oxford', note: 'Navy cloth, white paper', dark: false,
    c: { paper: '#f2f3f6', surface: '#fbfbfc', sunken: '#e6e8ee', ink: '#1a2030', graphite: '#5e6678', rule: '#d8dbe4',
      cloth: '#1f2d4a', 'cloth-ink': '#e6eaf3', 'cloth-dim': '#9aa7c2', brass: '#a8832f', 'brass-ink': '#6a5016', 'brass-soft': '#efe7d2', oxblood: '#9a2f36' },
  },
  {
    id: 'leather', name: 'Leather', note: 'Oxblood leather, cream paper', dark: false,
    c: { paper: '#f6f1ea', surface: '#fcfaf6', sunken: '#ece5da', ink: '#2a1d1a', graphite: '#6e5f58', rule: '#e0d6c9',
      cloth: '#4e1f24', 'cloth-ink': '#f3e6e2', 'cloth-dim': '#c09a96', brass: '#a87a35', 'brass-ink': '#6e4b17', 'brass-soft': '#f1e4cc', oxblood: '#8e2f2f' },
  },
  {
    id: 'parchment', name: 'Parchment', note: 'Walnut shelves, sepia paper', dark: false,
    c: { paper: '#efe6d4', surface: '#f8f2e6', sunken: '#e4d9c3', ink: '#2c2418', graphite: '#6d604b', rule: '#d9ccb2',
      cloth: '#4a3522', 'cloth-ink': '#f1e7d6', 'cloth-dim': '#bba78a', brass: '#9a6a2c', 'brass-ink': '#694515', 'brass-soft': '#ead8b8', oxblood: '#8a2e26' },
  },
  {
    id: 'slate', name: 'Slate', note: 'Grey and teal, plain and modern', dark: false,
    c: { paper: '#f1f2f4', surface: '#fbfbfc', sunken: '#e5e7ea', ink: '#1d2126', graphite: '#5f666f', rule: '#d8dbe0',
      cloth: '#2b3138', 'cloth-ink': '#e8ebee', 'cloth-dim': '#a0a8b1', brass: '#2f7f86', 'brass-ink': '#1d5a60', 'brass-soft': '#d9ecec', oxblood: '#a33a3a' },
  },
  {
    id: 'night', name: 'Night library', note: 'The dark green of Bookcloth', dark: true,
    c: { paper: '#131715', surface: '#1a1f1c', sunken: '#222824', ink: '#e4e8e5', graphite: '#98a39d', rule: '#2b322e',
      cloth: '#0f251e', 'cloth-ink': '#dfe9e3', 'cloth-dim': '#7f998d', brass: '#c9a063', 'brass-ink': '#e2c08c', 'brass-soft': '#33291b', oxblood: '#e08a84' },
    // The cloth is nearly as dark as the page, so filled buttons use brass.
    accent: { accent: '#c9a063', 'accent-ink': '#140f08' },
  },
  {
    id: 'lamplight', name: 'Lamplight', note: 'Warm and dim, for reading at night', dark: true,
    c: { paper: '#1a1612', surface: '#221d18', sunken: '#2b251f', ink: '#eee3d1', graphite: '#ab9d87', rule: '#372f27',
      cloth: '#2a1c12', 'cloth-ink': '#efe2cd', 'cloth-dim': '#a8927a', brass: '#d9a55a', 'brass-ink': '#ecc48a', 'brass-soft': '#3a2c1a', oxblood: '#e2907f' },
    accent: { accent: '#d9a55a', 'accent-ink': '#1a120a' },
  },
  {
    id: 'midnight', name: 'Midnight', note: 'Deep blue', dark: true,
    c: { paper: '#10151f', surface: '#161c28', sunken: '#1e2532', ink: '#e2e7ef', graphite: '#96a1b3', rule: '#283042',
      cloth: '#0a1120', 'cloth-ink': '#dde4f0', 'cloth-dim': '#7c8aa3', brass: '#d0ab6a', 'brass-ink': '#e6c88f', 'brass-soft': '#2f2a20', oxblood: '#e88f8f' },
    accent: { accent: '#2c4472', 'accent-ink': '#eef2f9' },
  },
  {
    id: 'black', name: 'Black', note: 'True black, kind to phone screens', dark: true,
    c: { paper: '#000000', surface: '#0e0e0e', sunken: '#1a1a1a', ink: '#e8e8e8', graphite: '#9b9b9b', rule: '#262626',
      cloth: '#000000', 'cloth-ink': '#e6e6e6', 'cloth-dim': '#8a8a8a', brass: '#c9a063', 'brass-ink': '#e2c08c', 'brass-soft': '#2a2216', oxblood: '#e08a84' },
    accent: { accent: '#c9a063', 'accent-ink': '#140f08' },
  },
]
const SYSTEM = { id: 'system', name: 'Match system', note: 'Bookcloth by day, Night library by night' }

export const TITLE_FONTS = [
  { id: 'literata', name: 'Literata', stack: '"Literata", Georgia, "Iowan Old Style", serif' },
  { id: 'georgia', name: 'Georgia', stack: 'Georgia, "Iowan Old Style", "Times New Roman", serif' },
  { id: 'atkinson', name: 'Atkinson Hyperlegible', stack: '"Atkinson Hyperlegible", system-ui, sans-serif' },
  { id: 'hanken', name: 'Hanken Grotesk', stack: '"Hanken Grotesk", system-ui, sans-serif' },
  { id: 'system', name: 'System', stack: 'system-ui, -apple-system, "Segoe UI", Roboto, sans-serif' },
]
export const UI_FONTS = [
  { id: 'hanken', name: 'Hanken Grotesk', stack: '"Hanken Grotesk", system-ui, -apple-system, "Segoe UI", sans-serif' },
  { id: 'atkinson', name: 'Atkinson Hyperlegible', stack: '"Atkinson Hyperlegible", system-ui, sans-serif' },
  { id: 'system', name: 'System', stack: 'system-ui, -apple-system, "Segoe UI", Roboto, sans-serif' },
]

const DEFAULTS = { theme: 'system', titleFont: 'literata', uiFont: 'hanken' }
let look = { ...DEFAULTS, ...prefs.get('appearance', {}) }

const VARS = [...Object.keys(THEMES[0].c), 'lift', 'lift-hover', 'focus', 'accent', 'accent-ink']

/** Put the saved theme and fonts on the page. Call before anything renders. */
export function applyAppearance() {
  const root = document.documentElement
  const t = THEMES.find(x => x.id === look.theme)
  if (t) {
    const vals = { ...t.c, focus: t.c.brass, ...(t.dark ? DARK_LIFT : LIGHT_LIFT), ...t.accent }
    for (const k of VARS) {
      if (vals[k]) root.style.setProperty(`--${k}`, vals[k])
      else root.style.removeProperty(`--${k}`)
    }
    root.style.colorScheme = t.dark ? 'dark' : 'light'
    root.dataset.shelfTheme = t.id
  } else {
    // Match system: the stylesheet's own light and dark colours.
    for (const k of VARS) root.style.removeProperty(`--${k}`)
    root.style.removeProperty('color-scheme')
    delete root.dataset.shelfTheme
  }
  const tf = TITLE_FONTS.find(f => f.id === look.titleFont) ?? TITLE_FONTS[0]
  const uf = UI_FONTS.find(f => f.id === look.uiFont) ?? UI_FONTS[0]
  root.style.setProperty('--serif', tf.stack)
  root.style.setProperty('--sans', uf.stack)
}

function save(patch) {
  look = { ...look, ...patch }
  prefs.set('appearance', look)
  applyAppearance()
  // Re-rendering replaces every button; keep keyboard focus on the same one.
  const focused = panel?.contains(document.activeElement) ? document.activeElement.dataset.key : null
  render()
  if (focused) $(`[data-key="${focused}"]`, panel)?.focus({ preventScroll: true })
}

/* ---------- The panel ---------- */

let panel = null
let restoreFocus = null

// Open means shown and not sliding out (hidden is only set once the slide ends).
export const settingsOpen = () => !!panel && !panel.hidden && (panel.classList.contains('in') || panel.classList.contains('opening'))

function themeCard(t) {
  const swatch = t.c
    ? h('span', { class: 'theme-preview', style: { '--p': t.c.paper, '--s': t.c.surface, '--c': t.c.cloth, '--ci': t.c['cloth-dim'], '--i': t.c.ink, '--g': t.c.rule, '--b': t.c.brass } },
      h('span', { class: 'tp-cloth' }, h('i'), h('i'), h('i')),
      h('span', { class: 'tp-paper' }, h('span', { class: 'tp-book' }), h('span', { class: 'tp-book' }, h('b')), h('span', { class: 'tp-book' })))
    : h('span', { class: 'theme-preview split' },
      ...[THEMES[0], THEMES.find(x => x.id === 'night')].map(x => h('span', { class: 'tp-half', style: { '--p': x.c.paper, '--s': x.c.surface, '--c': x.c.cloth, '--ci': x.c['cloth-dim'], '--g': x.c.rule, '--b': x.c.brass } },
        h('span', { class: 'tp-cloth' }, h('i'), h('i')), h('span', { class: 'tp-paper' }, h('span', { class: 'tp-book' }, h('b')), h('span', { class: 'tp-book' })))))
  const on = look.theme === t.id
  return h('button', { type: 'button', class: `theme-card${on ? ' on' : ''}`, role: 'radio', 'aria-checked': String(on), 'data-key': `theme-${t.id}`, onclick: () => save({ theme: t.id }) },
    swatch,
    h('span', { class: 'tc-name' }, t.name),
    h('span', { class: 'tc-note' }, t.note))
}

function fontList(list, key, sample) {
  return h('div', { class: `font-list ${key}`, role: 'radiogroup' }, list.map(f => {
    const on = look[key] === f.id
    return h('button', { type: 'button', class: `font-opt${on ? ' on' : ''}`, role: 'radio', 'aria-checked': String(on), 'data-key': `${key}-${f.id}`, onclick: () => save({ [key]: f.id }) },
      h('span', { class: 'fo-sample', style: { fontFamily: f.stack } }, sample),
      h('span', { class: 'fo-name' }, f.name),
      h('span', { class: 'fo-check' }, on ? icon('check') : null))
  }))
}

function render() {
  if (!panel) return
  const body = $('#settings-body', panel)
  const scroll = body.scrollTop
  const syncText = $('#sync-btn')?.textContent ?? ''
  body.replaceChildren(
    h('section', { class: 'set-section' },
      h('h3', {}, 'Bookshelf theme'),
      h('p', { class: 'set-help' }, 'Colours for Home, your shelves and the sidebar. The reader has its own themes under Aa.'),
      h('div', { class: 'theme-grid', role: 'radiogroup', 'aria-label': 'Bookshelf theme' }, [SYSTEM, ...THEMES].map(themeCard))),
    h('section', { class: 'set-section' },
      h('h3', {}, 'Title font'),
      h('p', { class: 'set-help' }, 'For book titles, shelf names and headings.'),
      fontList(TITLE_FONTS, 'titleFont', 'Middlemarch')),
    h('section', { class: 'set-section' },
      h('h3', {}, 'Interface font'),
      h('p', { class: 'set-help' }, 'For authors, buttons, menus and the sidebar.'),
      fontList(UI_FONTS, 'uiFont', 'George Eliot · 3 shelves')),
    h('section', { class: 'set-section' },
      h('h3', {}, 'Sync'),
      h('div', { class: 'set-row' },
        h('span', {}, syncText),
        h('button', { type: 'button', onclick: () => { close(); $('#sync-btn')?.click() } }, 'Sync settings…'))),
    h('section', { class: 'set-section' },
      h('h3', {}, 'About'),
      h('div', { class: 'set-row' },
        h('span', {}, $('#app-version')?.textContent || 'Better Bookshelf'),
        h('button', { type: 'button', disabled: $('#check-updates')?.disabled, onclick: () => { close(); $('#check-updates')?.click() } }, 'Check for updates')),
      look.theme !== DEFAULTS.theme || look.titleFont !== DEFAULTS.titleFont || look.uiFont !== DEFAULTS.uiFont
        ? h('button', { type: 'button', class: 'link reset-look', onclick: () => save({ ...DEFAULTS }) }, 'Reset theme and fonts')
        : null),
  )
  body.scrollTop = scroll
}

function onKey(e) {
  if (!settingsOpen() || document.querySelector('.lib-modal')) return
  if (e.key === 'Escape') {
    e.preventDefault()
    e.stopImmediatePropagation()
    close()
  } else if (e.key === 'Tab') {
    // Keep Tab inside the panel while it's open.
    const items = [...panel.querySelectorAll('button:not([disabled]), [href], input, select, textarea')]
      .filter(el => el.offsetParent !== null)
    if (!items.length) return
    const first = items[0], last = items[items.length - 1]
    if (!panel.contains(document.activeElement)) { e.preventDefault(); first.focus() }
    else if (e.shiftKey && document.activeElement === first) { e.preventDefault(); last.focus() }
    else if (!e.shiftKey && document.activeElement === last) { e.preventDefault(); first.focus() }
  }
}

export function openSettings() {
  if (document.querySelector('.lib-modal')) return
  closeMenu()
  $('#sidebar').classList.remove('open')
  restoreFocus = document.activeElement
  render()
  panel.hidden = false
  $('#settings-scrim').hidden = false
  // Let the hidden → shown change land before sliding in. Mark it open now so
  // a second press of the shortcut closes it rather than opening it again.
  panel.classList.add('opening')
  requestAnimationFrame(() => requestAnimationFrame(() => {
    if (!panel.classList.contains('opening')) return
    panel.classList.remove('opening')
    panel.classList.add('in')
  }))
  document.addEventListener('keydown', onKey, true)
  $('.close-x', panel).focus({ preventScroll: true })
}

export function close() {
  if (!settingsOpen()) return
  panel.classList.remove('in', 'opening')
  $('#settings-scrim').hidden = true
  document.removeEventListener('keydown', onKey, true)
  const reduce = matchMedia('(prefers-reduced-motion: reduce)').matches
  setTimeout(() => { if (!settingsOpen()) panel.hidden = true }, reduce ? 0 : 200)
  if (restoreFocus?.isConnected) restoreFocus.focus?.({ preventScroll: true })
}

export function initSettings() {
  panel = h('aside', { id: 'settings', 'aria-label': 'Settings', role: 'dialog', 'aria-modal': 'true', hidden: true },
    h('header', { class: 'settings-head' },
      h('h2', {}, 'Settings'),
      closeButton(close, 'close-x')),
    h('div', { id: 'settings-body' }))
  const scrim = h('div', { id: 'settings-scrim', hidden: true, onclick: close })
  document.body.append(scrim, panel)
  $('#settings-btn').onclick = openSettings
  document.addEventListener('keydown', e => {
    if ((e.ctrlKey || e.metaKey) && e.key === ',' && !$('#library-view').hidden && !document.querySelector('.lib-modal')) {
      e.preventDefault()
      settingsOpen() ? close() : openSettings()
    }
  })
}
