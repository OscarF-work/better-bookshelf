// Plays an audiobook with the browser's own <audio>. Used on desktop, and on
// Android when the native player isn't there.
//
// Engines share one interface, so the rest of the app never asks which one it
// has: load, play, pause, stop, seek, setSpeed, setSleep, position. They report
// through `onState` with the State from the native plugin:
//   { bookId, positionMs, durationMs, playing, buffering, speed, ended, error,
//     sleep: { mode, remainingMs } }
//
// All positions are milliseconds across the whole book, tracks laid end to end.
// Every track gets a new <audio> (a "deck"). Events from a deck that is no
// longer `cur` are ignored, which is what keeps a late `ended` or `error` from
// the previous track, or the previous book, from moving this one.

const TICK = 250
const FADE = 12_000 // the volume sinks over the last seconds of a sleep timer
const OFF = { mode: 'off', remainingMs: null }
const PRELOAD = 20_000 // get the next track ready this long before it's needed

export function createHtmlEngine({ onState }) {
  let req = null // what load() was given
  let cur = null // { audio, i, target, error }; target = place wanted before the file is ready
  let next = null // the following track, buffered ahead
  let want = false // the listener wants sound, whatever the element is doing
  let ended = false
  let error = null
  let resume = false // was playing when the error came, so skipping past it carries on
  let speed = 1
  let sleep = OFF // `endMs`: where a chapter timer stops
  let timer = null
  let lastTick = 0

  const total = () => req?.durationMs ?? 0
  const startOf = i => req.tracks[i].startMs
  const lengthOf = i => req.tracks[i].durationMs

  function trackAt(ms) {
    let i = 0
    while (i + 1 < req.tracks.length && startOf(i + 1) <= ms) i++
    return i
  }

  function position() {
    if (!req) return 0
    if (ended) return total()
    if (!cur) return req.positionMs
    // Until the file can seek, report where it will be, not where it is.
    const local = cur.target ?? cur.audio.currentTime * 1000
    return Math.min(total(), startOf(cur.i) + Math.min(local, lengthOf(cur.i) || local))
  }

  const state = () => ({
    bookId: req?.bookId ?? null,
    positionMs: position(),
    durationMs: total(),
    playing: want && !error,
    buffering: want && !error && !!cur && (cur.target != null || cur.audio.seeking || cur.audio.readyState < 3),
    speed,
    ended,
    error,
    sleep: { mode: sleep.mode, remainingMs: remaining() },
  })
  const emit = () => { if (req) onState(state()) }

  // ---------- Decks ----------

  function makeDeck(i, target) {
    const audio = new Audio()
    const deck = { audio, i, target, checked: false, error: null }
    audio.preload = 'auto'
    audio.preservesPitch = true
    audio.webkitPreservesPitch = true
    audio.defaultPlaybackRate = speed // survives the reset that a new src causes
    audio.playbackRate = speed
    const on = (type, fn) => audio.addEventListener(type, () => { if (deck === cur) fn() })
    // Any deck can seek once its length is known, the one waiting in line too.
    audio.addEventListener('loadedmetadata', () => { applyTarget(deck); if (deck === cur) emit() })
    on('canplay', () => {
      // Some players drop a seek made this early. Check once, and repeat it.
      if (!deck.checked && deck.landing != null && Math.abs(audio.currentTime - deck.landing) > 2) audio.currentTime = deck.landing
      deck.checked = true
      emit()
    })
    for (const t of ['playing', 'waiting', 'seeked', 'seeking']) on(t, emit)
    on('timeupdate', tick)
    on('pause', () => {
      // Paused by something other than us: headphones unplugged, another app.
      if (want && !audio.ended && !audio.error) { want = false; emit() }
    })
    on('ended', trackEnded)
    audio.addEventListener('error', () => {
      deck.error = audio.error
      if (deck === cur) fail(deck)
      else if (deck === next) next = null // try again when its turn comes
    })
    audio.src = req.tracks[i].src
    return deck
  }

  function applyTarget(deck) {
    if (deck.target == null) return
    const d = deck.audio.duration
    const s = deck.target / 1000
    deck.landing = Number.isFinite(d) ? Math.min(s, Math.max(0, d - 0.05)) : s
    deck.target = null
    if (deck.landing > 0 || deck.audio.currentTime > 0) deck.audio.currentTime = deck.landing
  }

  function drop(deck) {
    if (!deck) return
    deck.audio.pause()
    // Lets go of the file, so it can be deleted, and stops any download.
    deck.audio.removeAttribute('src')
    deck.audio.load()
  }

  function openTrack(i, target) {
    const old = cur
    if (next?.i === i && !next.error) {
      cur = next
      next = null
      cur.target = target
      cur.checked = false
      cur.audio.playbackRate = speed
      if (cur.audio.readyState >= 1) applyTarget(cur)
    } else {
      drop(next)
      next = null
      cur = makeDeck(i, target)
    }
    drop(old)
    if (want) start()
  }

  function start() {
    const deck = cur
    deck.audio.volume = 1
    deck.audio.play()?.catch(e => {
      // A newer pause, seek or book got there first: not a problem.
      if (deck !== cur || !want || e.name === 'AbortError') return
      if (e.name === 'NotAllowedError') { want = false; emit(); return }
      // NotSupportedError also arrives as an error event, with more detail.
      if (!deck.audio.error) { resume = true; want = false; error = 'The audio could not be played. Press play to try again.'; emit() }
    })
    run()
  }

  async function fail(deck) {
    const code = deck.audio.error?.code
    const track = req.tracks[deck.i]
    const name = track.path.split(/[\\/]/).pop()
    // Keep the place, so a retry carries on from here.
    if (deck.target == null) deck.target = deck.audio.currentTime * 1000
    resume = want
    want = false
    error = code === 3
      ? `Part of “${name}” is damaged and can’t be played. Try skipping ahead.`
      : code === 2
        ? 'The audio stopped loading. Press play to try again.'
        : `“${name}” can’t be played.`
    emit()
    if (code !== 4) return
    // The browser says the same for a missing file and an unknown format.
    let missing = false
    try {
      const r = await fetch(track.file ?? track.src, { headers: { Range: 'bytes=0-0' } })
      missing = !r.ok
      r.body?.cancel()
    } catch { return } // couldn't look; the plain message stands
    if (deck !== cur || !error) return
    const ext = /\.(\w{2,5})$/.exec(name)?.[1]?.toUpperCase()
    error = missing
      ? `“${name}” is missing. It may have been moved or deleted.`
      : `This computer has no decoder for ${ext ? `${ext} audio` : 'this audio'}.${/linux/i.test(navigator.userAgent) && !/android/i.test(navigator.userAgent)
        ? ' Installing your system’s GStreamer plugins (“libav” and “bad”) usually fixes this.' : ''}`
    emit()
  }

  function trackEnded() {
    if (!want) return
    const stopHere = sleep.mode === 'chapter' && Math.abs(sleep.endMs - (startOf(cur.i) + lengthOf(cur.i))) < 1500
    if (cur.i + 1 >= req.tracks.length) {
      want = false
      ended = true
      sleep = OFF
      emit()
      return
    }
    if (stopHere) { want = false; sleep = OFF }
    openTrack(cur.i + 1, 0)
    emit()
  }

  // ---------- Sleep timer and the clock ----------

  function chapterEnd() {
    // A seek can land a hair before the chapter it was meant for.
    const p = position() + 300
    return req.chapters.find(c => c.startMs > p)?.startMs ?? total()
  }

  function remaining() {
    if (sleep.mode === 'time') return Math.max(0, sleep.remainingMs)
    if (sleep.mode === 'chapter' && req) return Math.max(0, (sleep.endMs - position()) / speed)
    return null
  }

  function run() {
    if (timer) return
    lastTick = performance.now()
    let n = 0
    timer = setInterval(() => {
      tick()
      if (++n % 4 === 0) emit()
      if (!want) { clearInterval(timer); timer = null }
    }, TICK)
  }

  function tick() {
    const now = performance.now()
    const dt = now - lastTick
    lastTick = now
    if (!want || !cur) return
    // The timer only runs while there is sound: buffering doesn't use it up.
    const sounding = cur.target == null && cur.audio.readyState >= 3 && !cur.audio.seeking
    if (sleep.mode === 'time' && sounding) {
      sleep.remainingMs -= dt
      cur.audio.volume = Math.max(0, Math.min(1, sleep.remainingMs / FADE))
      if (sleep.remainingMs <= 0) return dozeOff()
    } else if (sleep.mode === 'chapter' && sounding && remaining() < TICK * 0.8) {
      // Stop a breath early, so the place stays in this chapter.
      return dozeOff()
    }
    const left = lengthOf(cur.i) - cur.audio.currentTime * 1000
    if (!next && cur.i + 1 < req.tracks.length && lengthOf(cur.i) && left < PRELOAD * speed) next = makeDeck(cur.i + 1, 0)
  }

  function dozeOff() {
    sleep = OFF
    pause()
  }

  // ---------- The interface ----------

  function load(request) {
    stop()
    req = request
    speed = request.speed ?? 1
    want = !!request.play
    const at = Math.max(0, Math.min(request.positionMs ?? 0, Math.max(0, total() - 1)))
    const i = trackAt(at)
    openTrack(i, at - startOf(i))
    emit()
  }

  function play() {
    if (!req) return
    want = true
    if (error) {
      // Try the same place again with a fresh element.
      const at = position()
      error = null
      const i = trackAt(at)
      drop(cur); cur = null
      openTrack(i, at - startOf(i))
    } else if (ended || position() >= total() - 200) {
      seek(0)
      start()
    } else if (cur.audio.ended && cur.i + 1 < req.tracks.length) {
      // Paused in the last instant of a track: carry on with the next one.
      openTrack(cur.i + 1, 0)
    } else start()
    emit()
  }

  function pause() {
    want = false
    cur?.audio.pause()
    if (cur) cur.audio.volume = 1
    emit()
  }

  function seek(ms) {
    if (!req) return
    const at = Math.max(0, Math.min(ms, total()))
    ended = false
    if (error) { error = null; want = resume }
    const i = trackAt(Math.min(at, Math.max(0, total() - 1)))
    const local = at - startOf(i)
    if (cur && cur.i === i && !cur.audio.error) {
      cur.target = local
      if (cur.audio.readyState >= 1) applyTarget(cur)
      if (want) start()
    } else openTrack(i, local)
    if (sleep.mode === 'chapter') sleep.endMs = chapterEnd()
    emit()
  }

  function setSpeed(v) {
    speed = v
    for (const d of [cur, next]) if (d) { d.audio.defaultPlaybackRate = v; d.audio.playbackRate = v }
    emit()
  }

  function setSleep(mode, ms) {
    sleep = { mode, remainingMs: mode === 'time' ? ms : null, endMs: mode === 'chapter' && req ? chapterEnd() : null }
    if (cur) cur.audio.volume = 1
    emit()
  }

  /** Let go of everything. No state is reported for a stopped book. */
  function stop() {
    clearInterval(timer)
    timer = null
    want = false
    const old = [cur, next]
    cur = next = req = null
    ended = false
    error = null
    sleep = OFF
    old.forEach(drop)
  }

  return { kind: 'html', load, play, pause, stop, seek, setSpeed, setSleep, position }
}
