// What the library and the player both need to know about a book: its cover,
// and for an audiobook, where you are in it.
import { api } from './api.js'
import { h, coverColor, pct, prefs, clock, span } from './util.js'
import { icon } from './menu.js'

export const isAudio = b => b?.format === 'audio'

/** Speed is remembered for each audiobook, by its fingerprint: a deleted
    book's id goes to the next one added. */
export const speedOf = b => prefs.get('audioSpeeds', {})[b?.file_hash] ?? 1
export function setSpeedOf(b, speed) {
  const all = prefs.get('audioSpeeds', {})
  if (speed == null || speed === 1) delete all[b.file_hash]
  else all[b.file_hash] = speed
  prefs.set('audioSpeeds', all)
}

/** Milliseconds in a saved audio location ("t:<ms>"), or null. */
export function placeMs(location) {
  const m = /^t:(\d+)/.exec(location ?? '')
  return m ? Number(m[1]) : null
}

/** Saved place in an audiobook, in ms. */
export const listenedMs = b => placeMs(b.progress?.location) ?? (b.progress?.fraction ?? 0) * (b.duration_ms ?? 0)

/** Listening time left at the speed you play this book. */
export const leftMs = b => Math.max(0, (b.duration_ms ?? 0) - listenedMs(b)) / speedOf(b)
export const leftLabel = b => (b.duration_ms ? `${span(leftMs(b))} left` : '')

/** Partway through. An audiobook is only done when its last seconds have
    played: 1% of a long one is still several minutes. */
export function nearEnd(b, at = 0.995) {
  if (isAudio(b) && b.duration_ms) return b.duration_ms - listenedMs(b) < 5000
  return (b.progress?.fraction ?? 0) >= at
}
export const inProgress = b => !b.finished_at && (b.progress?.fraction ?? 0) > 0 && !nearEnd(b)

/** "Resume at 62%", or the time for an audiobook. */
export const resumeAt = b => `Resume at ${isAudio(b) && b.duration_ms ? clock(listenedMs(b)) : pct(b.progress.fraction)}`
export const readVerb = b => (isAudio(b) ? 'Listen' : 'Read')
export function openLabel(b) {
  if (isAudio(b)) return b.finished_at ? 'Listen again' : inProgress(b) ? resumeAt(b) : 'Listen'
  return b.progress && !b.finished_at ? resumeAt(b) : 'Read'
}

export function coverEl(book) {
  const cover = h('div', { class: `cover${isAudio(book) ? ' audio' : ''}` })
  if (book.cover_path) {
    const src = api.fileUrl(book.cover_path)
    const img = h('img', { src, loading: 'lazy', alt: '', draggable: 'false' })
    img.onerror = () => { cover.classList.remove('square'); img.replaceWith(placeholder(book)) }
    // Audiobook covers are mostly square. Show all of it, on a blurred copy of
    // itself, instead of cutting the title off at the sides.
    if (isAudio(book)) {
      img.addEventListener('load', () => {
        if (img.naturalWidth <= img.naturalHeight * 0.85) return
        cover.classList.add('square')
        cover.style.setProperty('--art', `url("${src.replace(/["\\\n]/g, encodeURIComponent)}")`)
      })
    }
    cover.append(img)
  } else {
    cover.append(placeholder(book))
  }
  if (inProgress(book)) cover.append(h('span', { class: 'ribbon', title: `${pct(book.progress.fraction)} ${isAudio(book) ? 'played' : 'read'}` }))
  if (isAudio(book)) cover.append(h('span', { class: 'audio-badge', title: 'Audiobook', role: 'img', 'aria-label': 'Audiobook' }, icon('headphones')))
  return cover
}

function placeholder(book) {
  return h('div', { class: 'placeholder', style: { '--cloth': coverColor(book.title + book.authors.join()) } },
    h('div', { class: 't' }, book.title),
    book.authors.length ? h('div', { class: 'a' }, book.authors[0]) : null)
}
