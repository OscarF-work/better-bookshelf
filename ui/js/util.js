export const $ = (sel, root = document) => root.querySelector(sel)
export const $$ = (sel, root = document) => [...root.querySelectorAll(sel)]

export function h(tag, attrs = {}, ...children) {
  const el = document.createElement(tag)
  for (const [k, v] of Object.entries(attrs)) {
    if (v == null || v === false) continue
    if (k === 'class') el.className = v
    else if (k.startsWith('on')) el.addEventListener(k.slice(2), v)
    else if (k === 'style' && typeof v === 'object') {
      // Custom properties (--x) need setProperty; Object.assign ignores them.
      for (const [p, val] of Object.entries(v)) {
        if (p.startsWith('--')) el.style.setProperty(p, val)
        else el.style[p] = val
      }
    }
    else el.setAttribute(k, v === true ? '' : v)
  }
  for (const c of children.flat()) {
    if (c == null || c === false) continue
    el.append(c instanceof Node ? c : document.createTextNode(String(c)))
  }
  return el
}

let toastTimer
/** Show a short message. `action` ({ label, run }) adds a button, e.g. Undo.
    Returns a function that takes this message away early. */
export function toast(msg, ms = 3500, action) {
  const t = $('#toast')
  const text = document.createTextNode(msg)
  t.replaceChildren(text)
  if (action) {
    t.append(h('button', {
      class: 'toast-action',
      onclick: () => { t.hidden = true; clearTimeout(toastTimer); action.run() },
    }, action.label))
  }
  t.hidden = false
  clearTimeout(toastTimer)
  toastTimer = setTimeout(() => (t.hidden = true), action ? Math.max(ms, 6000) : ms)
  return () => { if (text.parentNode === t) t.hidden = true }
}

export function debounce(fn, ms) {
  let t
  return (...a) => {
    clearTimeout(t)
    t = setTimeout(() => fn(...a), ms)
  }
}

// Bookcloth colours for books without a cover image, picked from the title so
// a book always gets the same binding.
const CLOTHS = ['#2f4a3f', '#27384f', '#5a2a2e', '#7a5a2a', '#3d4148', '#4a3550', '#2d4f55', '#6b3b28']
export function coverColor(seed) {
  let x = 0
  for (const c of seed) x = (x * 31 + c.charCodeAt(0)) >>> 0
  return CLOTHS[x % CLOTHS.length]
}

export const pct = f => `${Math.round((f ?? 0) * 100)}%`

/** 1:02:03 or 2:05, for a place in an audiobook. */
export function clock(ms) {
  const s = Math.max(0, Math.round((ms || 0) / 1000))
  const two = n => String(n).padStart(2, '0')
  const hr = Math.floor(s / 3600), min = Math.floor(s / 60) % 60
  return hr ? `${hr}:${two(min)}:${two(s % 60)}` : `${min}:${two(s % 60)}`
}

/** "3 h 12 min", for a length of time. */
export function span(ms) {
  const m = Math.round((ms || 0) / 60000)
  if (m < 1) return 'less than a minute'
  const hr = Math.floor(m / 60)
  return hr ? (m % 60 ? `${hr} h ${m % 60} min` : `${hr} h`) : `${m} min`
}

/** "1 hour 2 minutes 3 seconds", for screen readers. */
export function spoken(ms) {
  const s = Math.max(0, Math.round((ms || 0) / 1000))
  const part = (n, word) => (n ? `${n} ${word}${n === 1 ? '' : 's'}` : null)
  return [part(Math.floor(s / 3600), 'hour'), part(Math.floor(s / 60) % 60, 'minute'), part(s % 60, 'second')].filter(Boolean).join(' ') || '0 seconds'
}

export const prefs = {
  get(key, fallback) {
    try {
      const v = localStorage.getItem(key)
      return v == null ? fallback : JSON.parse(v)
    } catch {
      return fallback
    }
  },
  set(key, value) {
    localStorage.setItem(key, JSON.stringify(value))
  },
}
