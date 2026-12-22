// Context menus, popovers and small dialogs for the library.
//
// One menu is open at a time. On wide screens with a mouse a menu opens at
// the pointer (or under its button); on phones it slides up from the bottom
// as a sheet, which is easier to reach with a thumb.

import { $, h } from './util.js'

let open = null // { el, close }

const narrow = () => matchMedia('(max-width: 760px), (pointer: coarse) and (max-width: 1024px)').matches

export function closeMenu() {
  open?.close()
}

export const menuOpen = () => !!open

/**
 * Show a floating layer. `at` is { x, y } (a point) or an element to anchor
 * under. Returns the layer element. `title` is shown on phone sheets.
 */
export function popover(content, { at, title, className = '', onClose } = {}) {
  closeMenu()
  const sheet = narrow()
  const layer = h('div', { class: `menu-layer${sheet ? ' sheet' : ''}` })
  const el = h('div', { class: `menu ${className}`, role: 'menu' },
    sheet && title ? h('div', { class: 'menu-title' }, h('span', {}, title), closeButton(() => close())) : null,
    content)
  layer.append(el)
  document.body.append(layer)

  const restore = document.activeElement
  const close = () => {
    if (open?.el !== el) return
    open = null
    layer.classList.add('closing')
    document.removeEventListener('keydown', onKey, true)
    window.removeEventListener('resize', onResize)
    setTimeout(() => layer.remove(), sheet ? 160 : 0)
    onClose?.()
    if (restore?.isConnected && document.activeElement?.closest?.('.menu-layer')) restore.focus?.()
  }
  const onKey = e => {
    if (e.key === 'Escape') {
      e.preventDefault()
      e.stopImmediatePropagation()
      close()
    } else if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      const items = [...el.querySelectorAll('.menu-item:not([disabled])')]
      if (!items.length) return
      e.preventDefault()
      const i = items.indexOf(document.activeElement)
      const next = e.key === 'ArrowDown' ? (i + 1) % items.length : (i <= 0 ? items.length - 1 : i - 1)
      items[next].focus()
    }
  }
  layer.addEventListener('pointerdown', e => { if (e.target === layer) close() })
  layer.addEventListener('contextmenu', e => { e.preventDefault(); if (e.target === layer) close() })
  document.addEventListener('keydown', onKey, true)
  // A menu at the pointer would be left floating in the wrong place, so it
  // closes when the window changes size. A phone sheet only closes when the
  // width changes (rotation): the on-screen keyboard shrinks the height when
  // a field in the sheet is tapped, and that mustn't close it.
  let lastWidth = innerWidth
  const onResize = () => {
    if (sheet && innerWidth === lastWidth) return
    lastWidth = innerWidth
    close()
  }
  window.addEventListener('resize', onResize)
  open = { el, close }

  if (!sheet) place(el, at)
  requestAnimationFrame(() => {
    layer.classList.add('shown')
    const first = el.querySelector('input, .menu-item:not([disabled])')
    // Focus moves into the menu for keyboard users; a text field only on desktop
    // (on phones it would pop the keyboard over the list).
    if (first && (first.tagName !== 'INPUT' || !sheet)) first.focus({ preventScroll: true })
  })
  return el
}

function place(el, at) {
  let x = 0, y = 0
  if (at instanceof Element) {
    const r = at.getBoundingClientRect()
    x = r.left
    y = r.bottom + 4
    el.dataset.anchorTop = r.top
  } else if (at) {
    ({ x, y } = at)
  }
  el.style.left = '0px'
  el.style.top = '0px'
  const w = el.offsetWidth, ht = el.offsetHeight
  const vw = innerWidth, vh = innerHeight
  if (x + w > vw - 8) x = Math.max(8, (at instanceof Element ? at.getBoundingClientRect().right : x) - w)
  if (y + ht > vh - 8) {
    const top = at instanceof Element ? Number(el.dataset.anchorTop) - 4 - ht : y - ht
    y = top >= 8 ? top : Math.max(8, vh - 8 - ht)
  }
  el.style.left = `${Math.round(x)}px`
  el.style.top = `${Math.round(y)}px`
}

/**
 * A menu of items: { label, icon, run, danger, disabled, hint, checked }
 * or '-' for a separator, or { swatches, current, run } for a colour row.
 */
export function menu(items, opts = {}) {
  const list = h('div', { class: 'menu-list' })
  for (const it of items.filter(Boolean)) {
    if (it === '-') {
      if (list.lastChild && !list.lastChild.classList.contains('menu-sep')) list.append(h('div', { class: 'menu-sep', role: 'separator' }))
      continue
    }
    if (it.swatches) {
      list.append(swatchRow(it))
      continue
    }
    list.append(h('button', {
      class: `menu-item${it.danger ? ' danger-item' : ''}`,
      role: it.checked != null ? 'menuitemcheckbox' : 'menuitem',
      'aria-checked': it.checked != null ? String(!!it.checked) : null,
      disabled: it.disabled,
      style: it.indent ? { paddingLeft: `${12 + it.indent * 16}px` } : null,
      onclick: () => { closeMenu(); it.run?.() },
    },
    h('span', { class: 'mi-icon', 'aria-hidden': 'true' }, it.icon ? icon(it.icon) : null),
    h('span', { class: 'mi-label' }, it.label),
    it.hint ? h('span', { class: 'mi-hint' }, it.hint) : null))
  }
  if (list.lastChild?.classList.contains('menu-sep')) list.lastChild.remove()
  return popover(list, opts)
}

function swatchRow({ swatches, current, run, label }) {
  return h('div', { class: 'menu-swatches', role: 'group', 'aria-label': label ?? 'Colour' },
    ...swatches.map(([name, color]) => h('button', {
      class: `swatch${color === current ? ' on' : ''}`,
      style: { '--c': color ?? 'transparent' },
      title: name,
      'aria-label': name,
      'aria-pressed': String(color === current),
      onclick: () => { closeMenu(); run(color) },
    })))
}

// Small line icons, drawn on the same 20px grid as the rest of the app.
const ICONS = {
  open: 'M4 4.5h5.5a2 2 0 0 1 2 2V16a1.5 1.5 0 0 0-1.5-1.5H4zM16 4.5h-2.5a2 2 0 0 0-2 2V16a1.5 1.5 0 0 1 1.5-1.5H16z',
  info: 'M10 17a7 7 0 1 0 0-14 7 7 0 0 0 0 14zM10 9v4.5M10 6.5v.01',
  shelf: 'M3 16.5h14M5 15.5V5h2.5v10.5M8.5 15.5V7H11v8.5M12.2 15.6l1.9-8.4 2.4.6-1.9 8.3',
  move: 'M3.5 10h11M11 6l4 4-4 4',
  remove: 'M5 10h10',
  check: 'm4.5 10.5 3.5 3.5 7.5-8',
  undo: 'M6 7.5H12a4 4 0 0 1 0 8H8M6 7.5l3-3M6 7.5l3 3',
  hide: 'M3 10s2.6-5 7-5 7 5 7 5-2.6 5-7 5-7-5-7-5zM10 12a2 2 0 1 0 0-4 2 2 0 0 0 0 4zM4 16 16 4',
  show: 'M3 10s2.6-5 7-5 7 5 7 5-2.6 5-7 5-7-5-7-5zM10 12a2 2 0 1 0 0-4 2 2 0 0 0 0 4z',
  tag: 'M3.5 4v5.2l7.3 7.3 5.7-5.7-7.3-7.3H4zM7 7.5v.01',
  trash: 'M4 6h12M8 6V4.5h4V6M5.5 6l.8 10h7.4l.8-10M8.5 9v4.5M11.5 9v4.5',
  select: 'M10 17a7 7 0 1 0 0-14 7 7 0 0 0 0 14zM7 10.2l2 2 4-4.4',
  rename: 'M4 16h3l8.5-8.5-3-3L4 13zM11 6l3 3',
  plus: 'M10 4v12M4 10h12',
  more: 'M5 10h.01M10 10h.01M15 10h.01',
  all: 'M3.5 3.5h5v5h-5zM11.5 3.5h5v5h-5zM3.5 11.5h5v5h-5zM11.5 11.5h5v5h-5z',
  close: 'M5 5l10 10M15 5 5 15',
  series: 'M5.5 16V6.5h3V16M9.5 16V4.5h3V16M13.6 16.2l1.2-9 2.4.4-1.2 9M3 16.5h14',
  stack: 'M4.5 7.5h9v9h-9zM7 5h9v9M9.5 2.5H18v9',
  folder: 'M3 6.5V15a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1V8a1 1 0 0 0-1-1H10L8.5 5H4a1 1 0 0 0-1 1.5z',
  up: 'M10 16V5M6 9l4-4 4 4',
  headphones: 'M4 13v-2.5a6 6 0 0 1 12 0V13M4 12.2h1.8a.8.8 0 0 1 .8.8v3a.8.8 0 0 1-.8.8H5a1 1 0 0 1-1-1zM16 12.2h-1.8a.8.8 0 0 0-.8.8v3a.8.8 0 0 0 .8.8h.8a1 1 0 0 0 1-1z',
  play: 'M6.5 4.2 15.5 10l-9 5.8z',
  pause: 'M7 4.5v11M13 4.5v11',
  bookmark: 'M6 3h8v14l-4-3-4 3z',
  moon: 'M16 11.6A6.6 6.6 0 0 1 8.4 4a6.6 6.6 0 1 0 7.6 7.6z',
  list: 'M4 5h12M4 10h12M4 15h8',
  keys: 'M3 6h14v8H3zM6 9h.01M9 9h.01M12 9h.01M7 11.5h6',
  restart: 'M4.5 5v3.5H8M4.8 8.2A6 6 0 1 1 4 11',
  down: 'M10 4v11M6 11l4 4 4-4',
}

export function icon(name) {
  const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg')
  svg.setAttribute('viewBox', '0 0 20 20')
  svg.setAttribute('aria-hidden', 'true')
  const p = document.createElementNS('http://www.w3.org/2000/svg', 'path')
  p.setAttribute('d', ICONS[name] ?? '')
  svg.append(p)
  if (name === 'more') svg.classList.add('dots')
  return svg
}

/** The round "x" in the top corner of a dialog or sheet. */
export function closeButton(onclick, cls = 'modal-close') {
  return h('button', { type: 'button', class: `icon-btn ${cls}`, 'aria-label': 'Close', title: 'Close', onclick }, icon('close'))
}

/** Ask for a line of text (or, with `multiline`, a note) in an in-app dialog. Resolves to the text or null. */
export function promptText({ title, label, value = '', placeholder = '', ok = 'Save', validate, multiline = false, allowEmpty = false }) {
  closeMenu()
  return new Promise(resolve => {
    const input = multiline
      ? h('textarea', { rows: 4, placeholder, 'aria-label': label ?? title }, value)
      : h('input', { type: 'text', value, placeholder, 'aria-label': label ?? title, maxlength: 80, autocomplete: 'off' })
    if (multiline) input.addEventListener('keydown', e => { if (e.key === 'Enter' && (e.ctrlKey || e.metaKey)) { e.preventDefault(); submit() } })
    const restore = document.activeElement
    const msg = h('p', { class: 'small field-msg', 'aria-live': 'polite' })
    const done = v => {
      dlg.remove()
      document.removeEventListener('keydown', onKey, true)
      if (restore?.isConnected) restore.focus?.({ preventScroll: true })
      resolve(v)
    }
    const submit = () => {
      const v = input.value.trim()
      if (!v && !allowEmpty) { input.focus(); return }
      const problem = validate?.(v)
      if (problem) { msg.textContent = problem; input.focus(); return }
      done(v)
    }
    const onKey = e => { if (e.key === 'Escape') { e.stopImmediatePropagation(); done(null) } }
    const dlg = h('div', { class: 'modal lib-modal', role: 'dialog', 'aria-modal': 'true', 'aria-label': title },
      h('form', { class: 'modal-card', onsubmit: e => { e.preventDefault(); submit() } },
        closeButton(() => done(null)),
        h('h3', {}, title),
        label ? h('label', { class: 'field-label' }, label) : null,
        input, msg,
        h('div', { class: 'modal-actions' },
          h('button', { type: 'button', onclick: () => done(null) }, 'Cancel'),
          h('button', { type: 'submit', class: 'primary' }, ok))))
    dlg.addEventListener('pointerdown', e => { if (e.target === dlg) done(null) })
    document.addEventListener('keydown', onKey, true)
    document.body.append(dlg)
    input.focus()
    input.select()
  })
}

/** Remember whether the last pointer was a finger, for long-press handling. */
export let lastPointer = 'mouse'
addEventListener('pointerdown', e => { lastPointer = e.pointerType }, true)

/**
 * Long-press on touch: calls `fn(e)` after `ms` if the finger stayed put, and
 * swallows the click that follows. Returns nothing; wires `el`.
 */
export function onLongPress(el, fn, ms = 450) {
  let timer = null, sx = 0, sy = 0, fired = false
  const cancel = () => { clearTimeout(timer); timer = null }
  el.addEventListener('pointerdown', e => {
    fired = false
    if (e.pointerType !== 'touch') return
    sx = e.clientX; sy = e.clientY
    cancel()
    timer = setTimeout(() => {
      timer = null
      fired = true
      navigator.vibrate?.(12)
      fn(e)
    }, ms)
  })
  el.addEventListener('pointermove', e => {
    if (timer && Math.hypot(e.clientX - sx, e.clientY - sy) > 10) cancel()
  })
  for (const t of ['pointerup', 'pointercancel', 'pointerleave']) el.addEventListener(t, cancel)
  // Lifting the finger after a long press can send a click to whatever the
  // menu just put under it (a sheet item). Drop that one click; a new touch
  // (a fresh pointerdown) is never affected.
  el.addEventListener('pointerup', () => {
    if (!fired) return
    const swallow = e => { if (!e.target.closest?.('.menu-layer')) return; e.preventDefault(); e.stopImmediatePropagation(); done() }
    const done = () => { removeEventListener('click', swallow, true); removeEventListener('pointerdown', done, true) }
    addEventListener('click', swallow, true)
    addEventListener('pointerdown', done, true)
  })
  el.addEventListener('click', e => {
    if (fired) { e.preventDefault(); e.stopImmediatePropagation(); fired = false }
  }, true)
  // Touch browsers also fire contextmenu on a long press: the timer handles it.
  el.addEventListener('contextmenu', e => {
    if (lastPointer === 'touch') { e.preventDefault(); e.stopImmediatePropagation() }
  }, true)
}

export { $ }
