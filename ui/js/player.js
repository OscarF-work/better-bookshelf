// The audiobook player: the full view, the bar under the library, and what
// they stand for (which book is loaded, where it is, saving the place).
//
// Sound comes from an engine, audio-html.js or audio-native.js. Both report the
// same State and take the same calls, so nothing below asks which one it is.
import { api, isAndroid, isMobile } from './api.js'
import { $, $$, h, toast, prefs, pct, clock, span, spoken, debounce } from './util.js'
import { menu, popover, closeMenu, menuOpen, icon, promptText, closeButton } from './menu.js'
import { coverEl, listenedMs, nearEnd, placeMs, speedOf, setSpeedOf } from './books.js'
import { createHtmlEngine } from './audio-html.js'
import { createNativeEngine, probeNative } from './audio-native.js'
import { initSession, sessionBook, sessionState, sessionClear } from './audio-session.js'

const SAVE_EVERY = 10_000
const SPEED = { min: 0.5, max: 3, step: 0.05 }
const PRESETS = [0.8, 1, 1.25, 1.5, 1.75, 2, 2.5]
const SLEEPS = [5, 10, 15, 30, 45, 60]
const SKIPS = [5, 10, 15, 30, 45, 60]
const wide = matchMedia('(min-width: 961px)')

// { back, fwd: seconds; scope: 'chapter' | 'book' for the scrubber }
const opts = { back: 15, fwd: 30, scope: 'chapter', ...prefs.get('audio', {}) }

let engine = null
let engineReady
// Resolves once the engine is chosen, has taken over a book that was already
// playing, and the places it saved while the app was closed are in the library.
const ready = new Promise(r => { engineReady = r })
let hooks = { showLibrary() {}, hideOthers() {}, refresh() {}, details() {}, sync() {} }

// The loaded book, or null: { book, info, chapters, durationMs, marks, saved, savedAt, chapter, track }
let cur = null
let st = null // last State from the engine
let gen = 0 // bumps on every open and close; slow work compares against it
let pausedAt = null // when sound stopped, for going back a little on resume
let scrubbing = null // ms under the thumb while it is being dragged
let ownSleepOff = false // the timer was turned off by hand, not by running out
let writes = Promise.resolve() // saves go out in order
let settling = Promise.resolve() // see settle()
let unsettled = 0 // how many of those are still going
let sleepToast = null // takes the sleep timer's message away
let syncTimer = null
let clockTimer = null

export const loadedAudioId = () => cur?.book.id ?? null
export const audioPlaying = () => !!st?.playing
const shown = () => !$('#player-view').hidden

// ---------- Time ----------

const now = () => (cur ? Math.min(engine?.position() ?? 0, cur.durationMs || Infinity) : 0)

function chapterAt(ms) {
  const list = cur?.chapters ?? []
  let i = 0
  // A seek can land a hair before the chapter it was meant for.
  while (i + 1 < list.length && list[i + 1].start_ms <= ms + 300) i++
  return i
}
const trackAt = ms => (cur?.info?.tracks ?? []).findLastIndex(t => t.start_ms <= ms + 50)

/** The stretch the scrubber covers. */
function scope() {
  const whole = { start: 0, end: cur?.durationMs ?? 0 }
  if (opts.scope === 'book' || !cur?.info) return whole
  const c = cur.chapters[cur.chapter]
  return c ? { start: c.start_ms, end: c.end_ms } : whole
}

// ---------- Opening and closing ----------

/** What the engines need to know. `src` is where <audio>
    finds each track; `file` can be fetched, to tell why one won't play. */
function requestFor(c, positionMs, play) {
  return {
    bookId: c.book.id,
    title: c.book.title,
    author: c.book.authors.join(', '),
    coverPath: c.book.cover_path ?? null,
    durationMs: c.durationMs,
    tracks: c.info.tracks.map(t => ({ path: t.path, durationMs: t.duration_ms, startMs: t.start_ms, src: t.url ?? api.fileUrl(t.path), file: api.fileUrl(t.path) })),
    chapters: c.chapters.map(x => ({ title: x.title, startMs: x.start_ms })),
    positionMs: Math.round(positionMs),
    speed: speedOf(c.book),
    skipBackMs: opts.back * 1000,
    skipForwardMs: opts.fwd * 1000,
    play,
  }
}

function withInfo(c, info) {
  c.info = info
  c.durationMs = info.duration_ms || c.book.duration_ms || 0
  c.chapters = info.chapters
}

/** Where to begin: the saved place, or the start for a finished book. */
function startPlace(b, durationMs) {
  const at = listenedMs({ ...b, duration_ms: durationMs })
  if (nearEnd({ ...b, duration_ms: durationMs })) return 0
  if (b.finished_at) {
    // Finished, and not opened since: from the top. If it has been played
    // again after that, carry on from there.
    if (!(Date.parse(b.last_opened_at) > Date.parse(b.finished_at) + 5000)) return 0
  }
  return at
}

/** After a long break, go back far enough to catch the thread again. */
function rewindFor(awayMs) {
  if (!(awayMs >= 5 * 60_000)) return 0
  return awayMs >= 24 * 3600_000 ? 20_000 : awayMs >= 3600_000 ? 10_000 : 5000
}
const backUp = (ms, away) => {
  const c = cur.chapters[chapterAt(ms)]
  return Math.max(Math.min(ms, c?.start_ms ?? 0), ms - rewindFor(away))
}

/**
 * Open an audiobook in the player. Resolves to true when it is loaded, false
 * when it could not be, and null when something else was opened meanwhile.
 */
export async function openAudiobook(book, { play = true } = {}) {
  if (cur?.book.id === book.id) {
    showPlayer()
    if (play && cur.info && !st?.playing) resume()
    return true
  }
  const token = ++gen
  const stale = () => token !== gen
  if (cur?.info && unsure()) {
    // First find out where the book that is loaded really got to.
    await settle()
    if (stale()) return null
  }
  leave()
  const c = cur = { book, info: null, chapters: [], durationMs: book.duration_ms ?? 0, marks: [], saved: null, savedAt: Date.now(), chapter: 0, track: 0 }
  st = null
  drawBook()
  showPlayer()
  try {
    await ready
    if (stale()) return null
    if (cur !== c) {
      // The service was playing all along, and has just been taken over.
      if (cur.book.id === book.id) {
        showPlayer()
        if (play && !st?.playing) resume()
        return true
      }
      leave()
      cur = c
      drawBook()
    }
    // The place may still be on its way to the library if this book was closed a moment ago.
    await settling
    await writes
    if (stale()) return null
    const [fresh, info] = await Promise.all([api.getBook(book.id), api.audioInfo(book.id)])
    if (stale()) return null
    c.book = fresh
    withInfo(c, info)
  } catch (e) {
    if (stale()) return null
    toast(`Could not open this audiobook: ${e?.message ?? e}`, 6000)
    closePlayer()
    return false
  }
  const from = startPlace(c.book, c.durationMs)
  const away = Date.now() - Date.parse(c.book.last_opened_at ?? '')
  const at = from ? backUp(from, away) : 0
  c.saved = Math.round(at)
  c.chapter = chapterAt(at)
  c.track = trackAt(at)
  drawBook()
  loadMarks()
  // Not marked as opened: that would give the old place a new time, and let it
  // beat a newer one from a device that hasn't synced yet. Listening does it.
  await engine.load(requestFor(c, at, play))
  return stale() ? null : true
}

/** Save and let go of the loaded book. `discard` skips saving (it was deleted). */
function leave({ discard = false } = {}) {
  if (!cur) return Promise.resolve()
  const id = cur.book.id
  if (!discard) save()
  clearTimeout(syncTimer)
  cur = null
  st = null
  pausedAt = null
  scrubbing = null
  sleepToast?.()
  sleepToast = null
  sessionClear()
  const done = Promise.resolve(engine?.stop())
  // The native player wrote the same place down as it stopped; it's been dealt with.
  if (engine?.kind === 'native') done.then(() => api.audiobook('clear_saved', { bookId: id, at: Date.now() })).catch(() => {})
  return done
}

/** Stop listening: the bar goes away and the library is as it was. */
export async function closePlayer({ discard = false } = {}) {
  if (!cur) return
  const token = ++gen
  if (!discard && cur.info && unsure()) {
    await settle()
    if (token !== gen || !cur) return
  }
  const had = shown()
  const stopped = leave({ discard })
  drawMini()
  drawReaderButton()
  if (had) hidePlayer()
  await Promise.all([stopped, writes])
  if (!discard) hooks.sync(true)
  hooks.refresh()
}

/** These books are about to be deleted: let go of the files first. */
export function releaseAudio(ids) {
  return ids.includes(cur?.book.id) ? closePlayer({ discard: true }) : Promise.resolve()
}

/** The library changed: follow edits to the loaded book, or its removal. */
export function audioLibraryChanged(all) {
  if (!cur) return
  const b = all.find(x => x.id === cur.book.id)
  if (!b) { closePlayer({ discard: true }); return }
  const same = b.title === cur.book.title && b.cover_path === cur.book.cover_path && b.authors.join() === cur.book.authors.join() && b.narrator === cur.book.narrator
  cur.book = b
  if (!same) drawBook()
}

// ---------- Saving the place ----------

/** Save if the place moved. A paused book writes nothing, so it never
    outranks a newer place from another device. */
function save({ force = false } = {}) {
  const c = cur
  // After a freeze the page's place is old. The service has the right one.
  if (!c?.info || !st || engine.unheard?.()) return writes
  const ms = Math.round(now())
  if (!force && ms === c.saved) return writes
  c.saved = ms
  c.savedAt = Date.now()
  return write(c.book, ms, c.durationMs)
}

/** Resolves to true when saved, false when the library had a newer place, and
    null when it failed. `when`: { at, finished }, see api.setProgress. */
function write(book, ms, durationMs, when) {
  writes = writes
    .then(() => api.setProgress(book.id, { location: `t:${ms}`, fraction: durationMs ? Math.min(1, ms / durationMs) : 0 }, when))
    .catch(e => { console.warn('Could not save the place', e); return null })
  return writes
}

/** Put a book at a place the listener chose, whether or not it is still loaded. */
function putPlace(book, ms, durationMs) {
  if (cur?.book.id === book.id && cur.info) {
    seekTo(ms)
    save({ force: true })
  } else write(book, Math.round(ms), durationMs)
  writes.then(() => { hooks.refresh(); hooks.sync(true) })
}
const saveSoon = debounce(() => save(), 400)

/** Tell other devices once listening has stopped for a moment. */
function syncAfterPause() {
  clearTimeout(syncTimer)
  syncTimer = setTimeout(async () => {
    if (st?.playing) return
    await writes
    hooks.sync(true)
  }, 3000)
}

/** Can the page be wrong about the loaded book, because it was frozen? */
const unsure = () => unsettled > 0 || !!engine?.unheard?.()

/**
 * Catch up with the native player after the page was frozen or closed: save
 * the places it wrote down, ask what it is doing now, and if it has let the
 * loaded book go, show that book where it really got to.
 */
function settle() {
  if (engine?.kind !== 'native') return Promise.resolve()
  unsettled++
  settling = settling.then(catchUp).catch(e => console.warn('audiobook player', e)).finally(() => { unsettled-- })
  return settling
}

async function catchUp() {
  await reconcile()
  const c = cur
  if (!c?.info) return
  await engine.refresh()
  if (c !== cur || !engine.gone()) return
  const b = await api.getBook(c.book.id)
  // Stay if the listener has moved it since, or if the page heard more than was saved.
  if (c !== cur || !engine.gone() || Math.round(now()) !== c.saved || !(Date.parse(b.last_opened_at ?? '') > engine.heard())) return
  c.saved = Math.round(listenedMs(b))
  engine.seek(c.saved)
}

/** Each place goes in with the time it was reached, so an old one can't win
    over a newer one, here or on another device. */
async function reconcile() {
  let list
  try {
    list = (await api.audiobook('saved_positions'))?.positions ?? []
  } catch (e) { console.warn('saved positions', e); return }
  let changed = false
  for (const p of list) {
    try {
      const b = await api.getBook(p.bookId).catch(() => null) // deleted since
      const dur = p.durationMs || b?.duration_ms || 0
      // Ids are reused after a delete: a place older than the book isn't its own.
      const added = Date.parse(b?.added_at ?? '') || 0
      const ended = dur > 0 && p.positionMs >= dur - 1500
      if (b && p.at > added && (Math.abs(p.positionMs - listenedMs(b)) > 1500 || (ended && !b.finished_at))) {
        const saved = await write(b, ended ? dur : Math.round(p.positionMs), dur, { at: p.at, finished: ended })
        if (saved == null) continue // keep it, and try again next time
        changed ||= saved
      }
      await api.audiobook('clear_saved', { bookId: p.bookId, at: p.at })
    } catch (e) { console.warn('saved position', e) }
  }
  if (changed) hooks.refresh()
}

/** Another device moved the book that is loaded here (see sync.js). */
export async function audioMoved(move) {
  if (unsure()) {
    // Don't defend a place that is itself out of date.
    await settle()
    const b = await api.getBook(move.book_id).catch(() => null)
    if (cur?.book.id !== move.book_id || b?.progress?.location !== move.to_location) return
  }
  const to = placeMs(move.to_location) ?? (move.to ?? 0) * (cur?.durationMs ?? 0)
  if (!cur?.info || Math.abs(to - now()) < 3000) return
  // The buttons are for this book, whatever is loaded when they're pressed.
  const { book, durationMs } = cur
  if (st?.playing) {
    // What you're hearing wins. Say so to the other devices, and offer theirs.
    save({ force: true }).then(() => hooks.sync(true))
    toast(`${move.device} is at ${clock(to)} in this book.`, 9000, { label: 'Go there', run: () => putPlace(book, to, durationMs) })
    return
  }
  const from = now()
  cur.saved = Math.round(to) // already in the library
  pausedAt = null
  engine.seek(to)
  toast(`Moved to ${clock(to)}, your place on ${move.device}.`, 9000, {
    label: 'Keep my place',
    run: () => putPlace(book, from, durationMs),
  })
}

/** Sync brought changes: bookmarks may be among them. */
export const audioSynced = () => { if (cur?.info) loadMarks() }

// ---------- What the engine says ----------

function onState(s, late = false) {
  if (!cur || s.bookId !== cur.book.id) return // the last word of the book before
  const was = st
  st = s
  const ms = now()
  // The service got here on its own and wrote down when. Take it from there.
  const recorded = late && !s.playing
  if (recorded) {
    cur.saved = Math.round(ms)
    settle().then(syncAfterPause)
  }
  if (was?.playing && !s.playing) {
    pausedAt = Date.now()
    if (!recorded) {
      if (s.ended) finish()
      else { save(); syncAfterPause() }
    }
    if (was.sleep?.mode !== 'off' && s.sleep.mode === 'off' && !ownSleepOff && !s.ended && !s.error && !engine.gone?.()) {
      const id = cur.book.id
      sleepToast = toast('The sleep timer stopped the book.', 9000, {
        label: '15 more minutes',
        run: () => { if (cur?.book.id === id) { setSleep('time', 15 * 60_000); resume() } },
      })
    }
  } else if (s.ended && !was?.ended && !was?.playing && was && !recorded) finish()
  if (s.playing) clearTimeout(syncTimer)
  ownSleepOff = false
  if (s.error && s.error !== was?.error && !shown()) toast(s.error, 7000)

  const chapter = chapterAt(ms), track = trackAt(ms)
  if (chapter !== cur.chapter && scrubbing == null) { cur.chapter = chapter; drawChapter() }
  if (track !== cur.track) { cur.track = track; save() }
  else if (s.playing && Date.now() - cur.savedAt >= SAVE_EVERY) save()

  if (engine.kind === 'html') {
    sessionState({ ...s, positionMs: ms })
    if (!was) sessionBook(cur.book, cur.chapters[cur.chapter]?.title)
  }
  draw()
}

function finish() {
  const c = cur
  c.saved = c.durationMs
  c.savedAt = Date.now()
  write(c.book, c.durationMs, c.durationMs, { finished: true }).then(() => { hooks.refresh(); hooks.sync(true) })
}

// ---------- Doing things ----------

async function resume() {
  const c = cur
  if (!c?.info) return
  if (unsettled) {
    await settling
    if (c !== cur || st?.playing) return
  }
  const at = now()
  const back = pausedAt && !st?.ended ? backUp(at, Date.now() - pausedAt) : at
  pausedAt = null
  if (back < at) engine.seek(back)
  engine.play()
}
export function pauseAudio() { if (st?.playing) engine.pause() }
const toggle = () => (st?.playing ? engine.pause() : resume())

function seekTo(ms) {
  if (!cur?.info) return
  pausedAt = null // they chose this place, so start exactly there
  engine.seek(Math.max(0, Math.min(ms, cur.durationMs)))
  saveSoon()
}
const skip = dir => seekTo(now() + dir * (dir < 0 ? opts.back : opts.fwd) * 1000)

function goChapter(dir) {
  if (!cur?.info) return
  const at = now(), i = chapterAt(at), list = cur.chapters
  // Back goes to the start of this chapter first, as on any player.
  if (dir < 0) seekTo(list[at - list[i].start_ms > 3000 ? i : Math.max(0, i - 1)].start_ms)
  else if (i + 1 < list.length) seekTo(list[i + 1].start_ms)
}

function setSpeed(v) {
  if (!cur?.info) return
  const speed = Math.round(Math.max(SPEED.min, Math.min(SPEED.max, v)) * 100) / 100
  setSpeedOf(cur.book, speed)
  engine.setSpeed(speed)
}
const speedNow = () => st?.speed ?? speedOf(cur?.book)
const times = v => `${Number(v.toFixed(2))}×`

function setSleep(mode, ms = null) {
  if (!cur?.info) return
  ownSleepOff = mode === 'off'
  engine.setSleep(mode, ms)
}

// ---------- Showing and hiding ----------

export function showPlayer() {
  if (!cur) return
  hooks.hideOthers()
  $('#player-view').hidden = false
  document.title = cur.book.title
  sidePanel(false)
  draw()
  drawChapter()
  $('#pl-play').focus({ preventScroll: true })
}

function hidePlayer() {
  closeMenu()
  $('#player-view').hidden = true
  document.title = 'Better Bookshelf'
  hooks.showLibrary()
  draw()
  $('#mini-open')?.focus({ preventScroll: true })
}

/** Another book is taking the screen; the sound goes on. */
export function coverPlayer() {
  closeMenu()
  $('#player-view').hidden = true
  document.title = 'Better Bookshelf'
}

// ---------- Drawing ----------

/** Everything that depends on the book, not on the place in it. */
function drawBook() {
  if (!cur) return
  const b = cur.book
  $('#pl-cover').replaceChildren(coverEl({ ...b, progress: null }))
  $('#pl-title').textContent = b.title
  $('#pl-author').textContent = b.authors.join(', ') || 'Unknown author'
  $('#pl-narrator').textContent = b.narrator ? `Read by ${b.narrator}` : ''
  $('#pl-narrator').hidden = !b.narrator
  $('#mini-cover').replaceChildren(coverEl({ ...b, progress: null }))
  $('#mini-title').textContent = b.title
  $('#mini-open').setAttribute('aria-label', `Open the player: ${b.title}`)
  $('#pl-chapters').replaceChildren(...cur.chapters.map((c, i) => h('button', {
    class: 'pl-chap', 'data-i': i, onclick: () => { seekTo(c.start_ms); if (!st?.playing) resume(); if (!wide.matches) sidePanel(false) },
  },
  h('span', { class: 'pc-mark', 'aria-hidden': 'true' }, h('i'), h('i'), h('i')),
  h('span', { class: 'pc-title' }, c.title || `Chapter ${i + 1}`),
  h('span', { class: 'pc-len' }, clock(c.end_ms - c.start_ms)))))
  $('#pl-count').textContent = cur.chapters.length || ''
  $('#pl-tab-chapters').setAttribute('aria-label', `Chapters, ${cur.chapters.length}`)
  for (const [sel, dir, n] of [['#pl-back', -1, opts.back], ['#pl-fwd', 1, opts.fwd], ['#mini-back', -1, opts.back], ['#mini-fwd', 1, opts.fwd]]) {
    $(sel).replaceChildren(skipIcon(dir, n))
    $(sel).setAttribute('aria-label', `${dir < 0 ? 'Back' : 'Forward'} ${n} seconds`)
    $(sel).title = `${dir < 0 ? 'Back' : 'Forward'} ${n} seconds`
  }
  if (engine?.kind === 'html' && cur.info && st) sessionBook(b, cur.chapters[cur.chapter]?.title)
  drawMarks()
  drawChapter()
  draw()
}

function skipIcon(dir, n) {
  // A round arrow with the number of seconds in it.
  const s = icon('')
  s.firstChild.setAttribute('d', dir < 0 ? 'M10 3.4a7 7 0 1 1-6.6 4.7M10 .9 7.4 3.4 10 5.9' : 'M10 3.4a7 7 0 1 0 6.6 4.7M10 .9l2.6 2.5L10 5.9')
  const t = document.createElementNS('http://www.w3.org/2000/svg', 'text')
  t.setAttribute('x', '10'); t.setAttribute('y', '12.7'); t.textContent = n
  s.append(t)
  s.classList.add('skip')
  return s
}

/** A new chapter began (or the scrubber changed what it covers). */
function drawChapter() {
  if (!cur) return
  const c = cur.chapters[cur.chapter]
  $('#pl-chapter').textContent = c?.title ?? ''
  for (const b of $$('.pl-chap')) {
    const on = Number(b.dataset.i) === cur.chapter
    b.classList.toggle('current', on)
    if (on) b.setAttribute('aria-current', 'true')
    else b.removeAttribute('aria-current')
  }
  revealChapter()
  const book = opts.scope === 'book'
  $('#pl-scope-chapter').classList.toggle('active', !book)
  $('#pl-scope-chapter').setAttribute('aria-pressed', String(!book))
  $('#pl-scope-book').classList.toggle('active', book)
  $('#pl-scope-book').setAttribute('aria-pressed', String(book))
  const s = scope()
  const slider = $('#pl-slider')
  slider.max = Math.max(1, s.end - s.start)
  slider.setAttribute('aria-label', book ? 'Place in the book' : 'Place in the chapter')
  $('#pl-ticks').replaceChildren(...(book && cur.chapters.length <= 120 ? cur.chapters.slice(1) : [])
    .map(x => h('i', { style: { left: `${(x.start_ms / cur.durationMs * 100).toFixed(3)}%` } })))
  $('#pl-prev').disabled = !cur.info
  $('#pl-next').disabled = !cur.info || cur.chapter >= cur.chapters.length - 1
  if (engine?.kind === 'html' && st) sessionBook(cur.book, c?.title)
}

function revealChapter() {
  const row = $('.pl-chap.current')
  const list = $('#pl-chapters')
  if (!row || !list.offsetHeight) return
  // Only this list scrolls, never the page around it.
  const top = row.offsetTop - list.offsetTop
  if (top < list.scrollTop || top + row.offsetHeight > list.scrollTop + list.clientHeight) {
    list.scrollTop = top - list.clientHeight / 2 + row.offsetHeight / 2
  }
}

/** The moving parts. Runs a few times a second while playing. */
function draw() {
  const on = !!cur
  document.body.classList.toggle('has-mini', on)
  clearTimeout(clockTimer)
  if (st?.playing && !document.hidden) clockTimer = setTimeout(draw, shown() ? 250 : 1000)
  drawMini()
  drawReaderButton()
  if (!on || !shown()) return
  const loading = !cur.info || !st || (st.buffering && st.playing)
  const playing = !!st?.playing
  const view = $('#player-view')
  view.classList.toggle('playing', playing && !loading)
  view.classList.toggle('waiting', loading && !st?.error)
  const play = $('#pl-play')
  play.classList.toggle('paused', !playing)
  play.setAttribute('aria-label', playing ? 'Pause' : 'Play')
  play.title = `${playing ? 'Pause' : 'Play'} (Space)`
  for (const b of ['#pl-play', '#pl-back', '#pl-fwd', '#pl-slider', '#pl-speed', '#pl-sleep', '#pl-mark']) $(b).disabled = !cur.info

  const speed = speedNow()
  const at = scrubbing ?? now()
  const s = scope()
  const len = Math.max(0, s.end - s.start), done = Math.max(0, Math.min(at - s.start, len))
  const slider = $('#pl-slider')
  if (scrubbing == null) slider.value = done
  slider.style.setProperty('--f-n', len ? done / len : 0)
  const c = cur.chapters[chapterAt(at)]
  slider.setAttribute('aria-valuetext', `${spoken(done)} of ${spoken(len)}${opts.scope === 'book' && c ? `, ${c.title}` : ''}`)
  $('#pl-elapsed').textContent = clock(done)
  $('#pl-remaining').textContent = `-${clock((len - done) / speed)}`
  $('#pl-remaining').title = speed === 1 ? 'Time left' : `Time left at ${times(speed)}`
  // While dragging over the whole book, say which chapter is under the thumb.
  if (opts.scope === 'book') $('#pl-chapter').textContent = c?.title ?? ''
  const left = (cur.durationMs - at) / speed
  $('#pl-overall').textContent = !cur.info ? 'Opening…'
    : st?.ended ? 'Finished'
      : [opts.scope === 'book' && cur.chapters.length > 1 ? `Chapter ${chapterAt(at) + 1} of ${cur.chapters.length}` : pct(cur.durationMs ? at / cur.durationMs : 0),
        `${span(left)} left in the book`].join(' · ')

  $('#pl-speed-val').textContent = times(speed)
  $('#pl-speed').classList.toggle('on', speed !== 1)
  $('#pl-speed').setAttribute('aria-label', `Speed, ${times(speed)}`)
  const sl = st?.sleep
  const timed = sl && sl.mode !== 'off'
  $('#pl-sleep').classList.toggle('on', !!timed)
  $('#pl-sleep-val').textContent = timed ? clock(sl.remainingMs) : 'Sleep'
  $('#pl-sleep').setAttribute('aria-label', timed ? `Sleep timer, ${spoken(sl.remainingMs)} left` : 'Sleep timer')
  const err = $('#pl-error')
  if (err.textContent !== (st?.error ?? '')) err.textContent = st?.error ?? ''
  err.hidden = !st?.error
  drawPops()
}
const pctOf = f => `${(f * 100).toFixed(3)}%`

function drawMini() {
  const bar = $('#mini-player')
  bar.hidden = !cur
  if (!cur || $('#library-view').hidden) return
  const at = now(), playing = !!st?.playing
  const c = cur.chapters[chapterAt(at)]
  const left = `${span((cur.durationMs - at) / speedNow())} left`
  $('#mini-sub').textContent = st?.error ?? (!cur.info ? 'Opening…' : st?.ended ? 'Finished' : [left, cur.chapters.length > 1 ? c?.title : null].filter(Boolean).join(' · '))
  $('#mini-bar').style.width = cur.durationMs ? pctOf(at / cur.durationMs) : '0%'
  const play = $('#mini-play')
  play.classList.toggle('paused', !playing)
  play.setAttribute('aria-label', playing ? 'Pause' : 'Play')
  play.disabled = !cur.info
}

/** While you read something else: one small button in the reader's bar. */
function drawReaderButton() {
  const b = $('#reader-audio-btn')
  b.hidden = !cur
  if (!cur) return
  const playing = !!st?.playing
  if (b.dataset.on === String(playing)) return
  b.dataset.on = playing
  b.classList.toggle('on', playing)
  b.replaceChildren(icon(playing ? 'pause' : 'headphones'))
  const label = `${playing ? 'Pause' : 'Play'} the audiobook`
  b.setAttribute('aria-label', label)
  b.title = `${label} “${cur.book.title}”`
}

// ---------- Chapters and bookmarks, beside the player or in a sheet ----------

let tab = 'chapters'
function sidePanel(open, which = tab) {
  const was = $('#pl-side').classList.contains('open')
  tab = which
  $('#pl-side').classList.toggle('open', open)
  $('#pl-side-scrim').hidden = !open || wide.matches
  for (const t of ['chapters', 'marks']) {
    const on = t === tab
    $(`#pl-tab-${t}`).setAttribute('aria-selected', String(on))
    $(`#pl-tab-${t}`).tabIndex = on ? 0 : -1
    $(`#pl-pane-${t}`).hidden = !on
  }
  revealChapter()
  if (open && !wide.matches) {
    const row = tab === 'chapters' ? $('.pl-chap.current') : null
    ;(row ?? $('#pl-side-close')).focus({ preventScroll: true })
  } else if (was && !open && !wide.matches && shown()) $(tab === 'marks' ? '#pl-marks-btn' : '#pl-chapters-btn').focus({ preventScroll: true })
}
const sheetOpen = () => !wide.matches && $('#pl-side').classList.contains('open')

async function loadMarks() {
  const c = cur
  try {
    const all = await api.annotations(c.book.id)
    if (c !== cur) return
    c.marks = all.filter(a => a.kind === 'bookmark' && placeMs(a.location) != null)
    sortMarks()
  } catch (e) {
    console.warn('Could not load bookmarks', e)
  }
  if (c === cur) drawMarks()
}
const sortMarks = () => cur.marks.sort((a, b) => placeMs(a.location) - placeMs(b.location) || a.id - b.id)

function drawMarks() {
  const out = $('#pl-marks')
  $('#pl-marks-count').textContent = cur.marks.length || ''
  if (!cur.marks.length) {
    out.replaceChildren(h('p', { class: 'notes-empty' }, isMobile
      ? 'Tap the ribbon at the top to mark a place. You can add a note to it.'
      : 'Press B, or the ribbon at the top, to mark a place. You can add a note to it.'))
    return
  }
  out.replaceChildren(...cur.marks.map(a => {
    const ms = placeMs(a.location)
    const go = () => { seekTo(ms); if (!wide.matches) sidePanel(false) }
    return h('div', { class: 'note-item bookmark' },
      h('button', { class: 'mark-go', 'aria-label': `Go to ${spoken(ms)}${a.chapter ? `, ${a.chapter}` : ''}`, onclick: go },
        h('strong', {}, clock(ms)), a.chapter ? h('span', {}, a.chapter) : null),
      a.note ? h('div', { class: 'n' }, a.note) : null,
      h('div', { class: 'meta' },
        h('button', { onclick: () => editMark(a) }, a.note ? 'Edit note' : 'Add note'),
        h('button', { class: 'del', onclick: () => removeMark(a) }, 'Delete')))
  }))
}

async function addMark() {
  const c = cur
  if (!c?.info) return
  const ms = Math.round(now())
  const near = c.marks.find(a => Math.abs(placeMs(a.location) - ms) < 2000)
  if (near) {
    toast('There is already a bookmark here.', 5000, { label: near.note ? 'Edit note' : 'Add note', run: () => editMark(near) })
    return
  }
  try {
    const a = await api.saveAnnotation(c.book.id, {
      kind: 'bookmark', location: `t:${ms}`, text: '', note: '', chapter: c.chapters[chapterAt(ms)]?.title ?? '', fraction: c.durationMs ? ms / c.durationMs : null,
    })
    if (c !== cur) return
    c.marks.push(a)
    sortMarks()
    drawMarks()
    toast(`Bookmarked ${clock(ms)}`, 5000, { label: 'Add note', run: () => editMark(a) })
  } catch (e) {
    toast(`Could not add the bookmark: ${e}`)
  }
}

async function editMark(a) {
  const c = cur
  const note = await promptText({
    title: `Bookmark at ${clock(placeMs(a.location))}`, label: a.chapter || 'Note', value: a.note ?? '', placeholder: 'Write a note', ok: 'Save note', multiline: true, allowEmpty: true,
  })
  if (note == null || note === (a.note ?? '')) return
  try {
    Object.assign(a, await api.saveAnnotation(a.book_id, { ...a, note }))
    if (cur && c === cur) drawMarks()
  } catch (e) {
    toast(`Could not save: ${e}`)
  }
}

async function removeMark(a) {
  const c = cur
  try {
    await api.deleteAnnotation(c.book.id, a.id)
  } catch (e) {
    toast(`Could not delete: ${e}`)
    return
  }
  if (c !== cur) return
  c.marks = c.marks.filter(x => x !== a)
  drawMarks()
  toast('Bookmark deleted', 6000, {
    label: 'Undo',
    run: async () => {
      try {
        const { id, ...rest } = a
        const back = await api.saveAnnotation(c.book.id, rest)
        if (c !== cur) return
        c.marks.push(back)
        sortMarks()
        drawMarks()
      } catch (e) { toast(`Could not restore it: ${e}`) }
    },
  })
}

// ---------- Speed, sleep and the other pop-ups ----------

let pops = [] // functions that keep an open pop-up in step
const drawPops = () => { for (const f of pops) f() }

function pop(title, body, at, update) {
  update?.() // filled in first, so it is placed by its real size
  const el = popover([h('div', { class: 'pl-pop-head' }, h('span', {}, title), closeButton(closeMenu, 'close-x')), body],
    { at, className: 'pl-pop', onClose: () => { pops = [] } })
  el.setAttribute('role', 'dialog')
  el.setAttribute('aria-label', title)
  pops = update ? [update] : []
  return el
}

function speedPop() {
  const val = h('output', { class: 'speed-now' })
  const slider = h('input', { type: 'range', min: SPEED.min, max: SPEED.max, step: SPEED.step, 'aria-label': 'Speed', oninput: e => setSpeed(+e.target.value) })
  const step = d => h('button', { class: 'round-btn', 'aria-label': d < 0 ? 'Slower' : 'Faster', onclick: () => setSpeed(speedNow() + d * SPEED.step) }, icon(d < 0 ? 'remove' : 'plus'))
  const chips = PRESETS.map(p => h('button', { class: 'pl-chip', 'data-v': p, onclick: () => setSpeed(p) }, times(p)))
  const note = h('p', { class: 'pl-pop-note' })
  pop('Speed', h('div', { class: 'speed-pop' },
    h('div', { class: 'speed-row' }, step(-1), val, step(1)), slider, h('div', { class: 'pl-chips' }, chips), note),
  $('#pl-speed'), () => {
    const v = speedNow()
    val.textContent = times(v)
    if (document.activeElement !== slider || +slider.value !== v) slider.value = v
    slider.setAttribute('aria-valuetext', `${Number(v.toFixed(2))} times`)
    slider.style.setProperty('--f-n', (v - SPEED.min) / (SPEED.max - SPEED.min))
    for (const c of chips) { const on = +c.dataset.v === v; c.classList.toggle('on', on); c.setAttribute('aria-pressed', String(on)) }
    note.textContent = `${span((cur.durationMs - now()) / v)} left in the book at this speed`
  })
}

function sleepPop() {
  const body = h('div', { class: 'sleep-pop' })
  let mode = null, line = null
  const pick = (m, ms) => { setSleep(m, ms); closeMenu() }
  const add = min => setSleep('time', (st?.sleep?.remainingMs ?? 0) + min * 60_000)
  pop('Sleep timer', body, $('#pl-sleep'), () => {
    const sl = st?.sleep ?? { mode: 'off' }
    if (sl.mode !== mode) {
      mode = sl.mode
      line = h('strong', {})
      body.replaceChildren(...[
        mode !== 'off' ? h('div', { class: 'sleep-now' },
          h('p', {}, mode === 'chapter' ? 'Stops at the end of the chapter, in ' : 'Stops in ', line),
          h('div', { class: 'pl-chips' },
            h('button', { class: 'pl-chip', onclick: () => add(5) }, '+5 min'),
            h('button', { class: 'pl-chip', onclick: () => add(15) }, '+15 min'),
            h('button', { class: 'pl-chip off', onclick: () => pick('off') }, 'Turn off'))) : null,
        h('div', { class: 'menu-list' },
          ...SLEEPS.map(m => h('button', { class: 'menu-item', onclick: () => pick('time', m * 60_000) }, h('span', { class: 'mi-label' }, m === 60 ? '1 hour' : `${m} minutes`))),
          h('button', { class: 'menu-item', onclick: () => pick('chapter') }, h('span', { class: 'mi-label' }, 'End of chapter'))),
      ].filter(Boolean))
    }
    line.textContent = clock(sl.remainingMs)
  })
}

function skipPop() {
  const row = (label, key) => {
    const chips = SKIPS.map(n => h('button', {
      class: `pl-chip${opts[key] === n ? ' on' : ''}`, 'aria-pressed': String(opts[key] === n), 'aria-label': `${n} seconds`,
      onclick: e => {
        opts[key] = n
        prefs.set('audio', opts)
        for (const c of chips) { c.classList.toggle('on', c === e.currentTarget); c.setAttribute('aria-pressed', String(c === e.currentTarget)) }
        drawBook()
      },
    }, n))
    return h('div', { role: 'group', 'aria-label': label }, h('p', { class: 'field-label' }, label), h('div', { class: 'pl-chips' }, chips))
  }
  pop('Skip buttons', h('div', { class: 'skip-pop' }, row('Back, in seconds', 'back'), row('Forward, in seconds', 'fwd')), $('#pl-more'))
}

function keysDialog() {
  const close = () => { dlg.remove(); document.removeEventListener('keydown', onEsc, true); $('#pl-more').focus({ preventScroll: true }) }
  const onEsc = e => { if (e.key === 'Escape') { e.preventDefault(); e.stopImmediatePropagation(); close() } }
  const key = (...k) => k.flatMap((x, i) => (i ? [' ', h('kbd', {}, x)] : [h('kbd', {}, x)]))
  const done = h('button', { class: 'primary', onclick: close }, 'Done')
  const dlg = h('div', { class: 'modal lib-modal', role: 'dialog', 'aria-modal': 'true', 'aria-label': 'Keyboard shortcuts' },
    h('div', { class: 'modal-card' }, closeButton(close), h('h3', {}, 'Keyboard shortcuts'),
      h('dl', { class: 'keys' }, ...[
        [key('Space'), 'Play and pause'],
        [key('←', '→'), 'Skip back and forward'],
        [[...key('Shift'), ' + ', ...key('←', '→')], 'Previous and next chapter'],
        [key('[', ']'), 'Slower and faster'],
        [key('B'), 'Bookmark this place'],
        [key('T'), 'Chapters'],
        [key('N'), 'Bookmarks'],
        [key('S'), 'Sleep timer'],
        [key('Esc'), 'Back to the library. The book keeps playing.'],
      ].flatMap(([k, d]) => [h('dt', {}, k), h('dd', {}, d)])),
      h('div', { class: 'modal-actions' }, done)))
  dlg.addEventListener('pointerdown', e => { if (e.target === dlg) close() })
  document.addEventListener('keydown', onEsc, true)
  document.body.append(dlg)
  done.focus()
}

function moreMenu() {
  const id = cur?.book.id
  menu([
    { label: 'Skip buttons…', icon: 'restart', run: skipPop },
    { label: 'Start from the beginning', icon: 'undo', run: () => { const from = now(); seekTo(0); toast('Back at the beginning', 5000, { label: 'Undo', run: () => { if (cur?.book.id === id) seekTo(from) } }) } },
    { label: 'Book details', icon: 'info', run: () => { hidePlayer(); hooks.details(id) } },
    isMobile ? null : { label: 'Keyboard shortcuts', icon: 'keys', hint: '?', run: keysDialog },
    '-',
    { label: 'Stop listening', icon: 'close', run: () => closePlayer() },
  ], { at: $('#pl-more'), title: cur?.book.title })
}

// ---------- Keys ----------

let clicked = null // the button that has focus because it was clicked, not reached by keyboard

function onKey(e) {
  if (!shown() || !cur || menuOpen() || document.querySelector('.lib-modal')) return
  const t = e.target
  const slider = t.id === 'pl-slider'
  if (t.matches?.('input, textarea, select') && !slider) return
  const k = e.key
  if (k === 'Escape') {
    if (scrubbing != null) { scrubbing = null; draw() }
    else if (sheetOpen()) sidePanel(false)
    else hidePlayer()
  } else if (e.ctrlKey || e.metaKey || e.altKey) return
  else if (k === ' ' || k === 'k') {
    // Space presses a button you've moved to with the keyboard. After a click
    // it means play and pause, whichever button was clicked.
    if (k === ' ' && t.matches?.('button') && t !== clicked && t.id !== 'pl-play') return
    if (!e.repeat) toggle()
  } else if (k === 'ArrowLeft') e.shiftKey ? goChapter(-1) : skip(-1)
  else if (k === 'ArrowRight') e.shiftKey ? goChapter(1) : skip(1)
  else if (k === '[' || k === '<') setSpeed(speedNow() - SPEED.step)
  else if (k === ']' || k === '>') setSpeed(speedNow() + SPEED.step)
  else if (k === 'b') addMark()
  else if (k === 't') sidePanel(!sheetOpen() || tab !== 'chapters', 'chapters')
  else if (k === 'n') sidePanel(!sheetOpen() || tab !== 'marks', 'marks')
  else if (k === 's') { if (cur.info) sleepPop() }
  else if (k === '?') keysDialog()
  else return
  e.preventDefault()
}

// ---------- Setup ----------

function wire() {
  $('#pl-close').onclick = hidePlayer
  $('#pl-play').onclick = $('#mini-play').onclick = toggle
  $('#pl-back').onclick = $('#mini-back').onclick = () => skip(-1)
  $('#pl-fwd').onclick = $('#mini-fwd').onclick = () => skip(1)
  $('#pl-prev').onclick = () => goChapter(-1)
  $('#pl-next').onclick = () => goChapter(1)
  $('#pl-mark').onclick = addMark
  $('#pl-more').onclick = moreMenu
  $('#pl-speed').onclick = speedPop
  $('#pl-sleep').onclick = sleepPop
  $('#pl-chapters-btn').onclick = () => sidePanel(true, 'chapters')
  $('#pl-marks-btn').onclick = () => sidePanel(true, 'marks')
  $('#pl-side-close').onclick = $('#pl-side-scrim').onclick = () => sidePanel(false)
  $('#pl-tab-chapters').onclick = () => sidePanel($('#pl-side').classList.contains('open'), 'chapters')
  $('#pl-tab-marks').onclick = () => sidePanel($('#pl-side').classList.contains('open'), 'marks')
  $('#pl-tabs').addEventListener('keydown', e => {
    if (e.key !== 'ArrowLeft' && e.key !== 'ArrowRight') return
    e.preventDefault()
    e.stopPropagation()
    const to = tab === 'chapters' ? 'marks' : 'chapters'
    sidePanel($('#pl-side').classList.contains('open'), to)
    $(`#pl-tab-${to}`).focus()
  })
  $('#mini-open').onclick = showPlayer
  $('#mini-close').onclick = () => closePlayer()
  $('#reader-audio-btn').onclick = toggle
  for (const s of ['chapter', 'book']) {
    $(`#pl-scope-${s}`).onclick = () => { opts.scope = s; prefs.set('audio', opts); drawChapter(); draw() }
  }
  // Drag to look, let go to move: seeking on every pixel would stutter.
  const slider = $('#pl-slider')
  let from = 0
  slider.addEventListener('input', () => {
    if (scrubbing == null) from = scope().start
    scrubbing = from + Number(slider.value)
    draw()
  })
  slider.addEventListener('change', () => {
    const to = scrubbing
    scrubbing = null
    if (to != null) seekTo(to)
    draw()
  })
  document.addEventListener('keydown', onKey)
  $('#player-view').addEventListener('pointerdown', e => { clicked = e.target.closest('button') })
  $('#player-view').addEventListener('focusin', e => { if (e.target !== clicked) clicked = null })
  wide.addEventListener?.('change', () => sidePanel(false))
}

/**
 * `hideOthers` clears the screen for the player, `showLibrary` brings the
 * library back, `refresh` reloads it, `details(id)` opens a book's details and
 * `sync(force)` shares the place with other devices.
 */
export async function initPlayer(h_) {
  hooks = { ...hooks, ...h_ }
  wire()
  await (async () => {
    const native = isAndroid ? await probeNative() : null
    engine = native ? await createNativeEngine({ onState, onLost: () => settle().then(resume) }) : createHtmlEngine({ onState })
    if (engine.kind === 'html') {
      initSession({ play: () => { if (cur && !st?.playing) resume() }, pause: pauseAudio, skip, chapter: goChapter, seekTo, stop: () => closePlayer() })
      return
    }
    // The service may have been playing all along, with the page closed.
    const id = native.bookId
    if (id == null) return
    const [book, info] = await Promise.all([api.getBook(id), api.audioInfo(id)])
    // A book tapped in the meantime waits for `ready`, and sorts it out then.
    const c = cur = { book, info: null, chapters: [], durationMs: 0, marks: [], saved: null, savedAt: 0, chapter: 0, track: 0 }
    withInfo(c, info)
    // The service has written this place down itself, with its own time.
    c.saved = Math.round(native.positionMs)
    c.chapter = chapterAt(native.positionMs)
    c.track = trackAt(native.positionMs)
    engine.attach({ ...requestFor(c, native.positionMs, false), speed: native.speed ?? 1 }, native)
    drawBook()
    loadMarks()
  })().catch(e => {
    console.warn('audiobook player', e)
    engine ??= createHtmlEngine({ onState })
  })
  await settle()
  engineReady()
  document.addEventListener('visibilitychange', () => {
    if (document.hidden) save()
    else {
      settle()
      draw()
    }
  })
  addEventListener('pagehide', () => save())
}
