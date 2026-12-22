// The Android player: a media service in tauri-plugin-audiobook, which keeps
// playing with the screen off and shows its own notification. Same interface as
// audio-html.js.
import { api } from './api.js'

const OFF = { mode: 'off', remainingMs: null }

/** Is the plugin there? Resolves to its state, or null to use <audio> instead. */
export async function probeNative() {
  try {
    return await api.audiobook('get_state') ?? {}
  } catch (e) {
    const why = String(e?.message ?? e)
    if (/not found|not allowed|unsupported|not implemented|unknown/i.test(why)) return null
    // It is there but had a problem; that's no reason to give up background play.
    console.warn('audiobook plugin', why)
    return {}
  }
}

export async function createNativeEngine({ onState }) {
  let req = null
  let st = null // last State for this book
  let at = 0 // performance.now() when it arrived
  let hold = null // { ms, n }: a seek on its way; older positions are ignored until it lands
  let gone = false // the service has let the book go (closed from the notification)
  let gen = 0
  let calls = Promise.resolve()

  // Commands run one after another, so a quick stop and load can't swap places.
  const send = (cmd, args) => {
    const mine = gen
    const p = calls.then(() => api.audiobook(cmd, args))
    calls = p.catch(() => {})
    return p.then(s => { if (mine === gen) take(s, cmd); return s }, e => {
      if (mine === gen && req) emit({ ...(st ?? blank()), playing: false, buffering: false, error: `The player had a problem: ${e?.message ?? e}` })
    })
  }

  const blank = () => ({
    bookId: req.bookId, positionMs: req.positionMs, durationMs: req.durationMs, playing: !!req.play, buffering: !!req.play,
    speed: req.speed ?? 1, ended: false, error: null, sleep: OFF,
  })

  function emit(s) {
    st = s
    at = performance.now()
    onState({ ...s, positionMs: position() })
  }

  function take(s, cmd) {
    if (!s || !req) return
    if (s.bookId == null) {
      // The answer to a stop, or loading hasn't reached the service yet.
      if (cmd === 'load' || !st || loading) return
      if (!gone) {
        // Closed from the notification, or by Android to save memory.
        const place = position()
        gone = true
        emit({ ...st, positionMs: place, playing: false, buffering: false, error: s.error ?? null, sleep: OFF })
      }
      if (cmd === 'play') play() // it was gone before we knew: load it again
      return
    }
    if (s.bookId !== req.bookId) return // the last event of the book before
    gone = false
    emit({ ...s, durationMs: s.durationMs || req.durationMs, sleep: s.sleep ?? OFF })
  }

  function position() {
    if (hold) return hold.ms
    if (!st) return req?.positionMs ?? 0
    const run = st.playing && !st.buffering ? (performance.now() - at) * st.speed : 0
    // Events come about once a second; don't run far ahead if they stop.
    return Math.max(0, Math.min(st.positionMs + Math.min(run, 5000 * st.speed), st.durationMs || Infinity))
  }

  let loading = 0
  function load(request) {
    gen++
    req = request
    st = null
    hold = null
    gone = false
    const { durationMs, tracks, chapters, ...rest } = request
    const mine = ++loading
    emit(blank())
    return send('load', { request: {
      ...rest,
      tracks: tracks.map(t => ({ path: t.path, durationMs: t.durationMs })),
      chapters: chapters.map(c => ({ title: c.title, startMs: c.startMs })),
    } }).finally(() => { if (loading === mine) loading = 0 })
  }

  /** Take over a book the service was already playing when the page started. */
  function attach(request, state) {
    gen++
    req = request
    hold = null
    gone = false
    take(state)
  }

  function play() {
    if (!req) return
    if (gone) return load({ ...req, positionMs: position(), speed: st.speed, play: true })
    if (st?.ended) seek(0)
    return send('play')
  }

  function seek(ms) {
    if (!req) return
    const to = Math.round(Math.max(0, Math.min(ms, req.durationMs)))
    if (gone) { emit({ ...st, positionMs: to, ended: false }); return }
    const mine = hold = { ms: to }
    onState({ ...(st ?? blank()), positionMs: to, ended: false })
    return send('seek', { positionMs: to }).finally(() => {
      if (hold !== mine) return // a later seek is still going
      hold = null
      if (st) onState({ ...st, positionMs: position() })
    })
  }

  const events = await api.onAudiobookState(s => take(s)).catch(e => { console.warn('audiobook events', e); return null })
  if (!events) {
    // Without events, ask. Slower, but nothing gets stuck.
    setInterval(() => { if (req && st?.playing) send('get_state') }, 1000)
  }

  return {
    kind: 'native', load, attach, play, seek, position,
    pause: () => (gone ? undefined : send('pause')),
    setSpeed: v => {
      if (gone) return emit({ ...st, speed: v })
      // Count what has played so far at the old speed before switching.
      if (st) emit({ ...st, positionMs: position(), speed: v })
      return send('set_speed', { speed: v })
    },
    setSleep: (mode, ms) => (gone ? undefined : send('set_sleep', { mode, ms: Math.round(ms ?? 0) })),
    refresh: () => (req ? send('get_state') : undefined),
    async stop() {
      gen++
      req = null
      st = null
      hold = null
      await (calls = calls.then(() => api.audiobook('stop')).catch(() => {}))
    },
  }
}
