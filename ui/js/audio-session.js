// Media keys, headset buttons and the system's "now playing" card, for the
// <audio> engine. On Android the native service does this itself.
import { api } from './api.js'

const ms = navigator.mediaSession
let shown = null
let art = { path: null, url: null, list: [] } // the cover, as something the system can load

/** `act` is { play, pause, skip(±1), chapter(±1), seekTo(ms), stop }. */
export function initSession(act) {
  if (!ms) return
  const on = (name, fn) => { try { ms.setActionHandler(name, fn) } catch { /* this system has no such button */ } }
  on('play', act.play)
  on('pause', act.pause)
  on('stop', act.stop)
  on('seekbackward', () => act.skip(-1))
  on('seekforward', () => act.skip(1))
  on('previoustrack', () => act.chapter(-1))
  on('nexttrack', () => act.chapter(1))
  on('seekto', d => { if (d.seekTime != null) act.seekTo(d.seekTime * 1000) })
}

export async function sessionBook(book, chapter) {
  if (!ms || !window.MediaMetadata) return
  shown = `${book.id}:${chapter}`
  const put = artwork => {
    ms.metadata = new MediaMetadata({ title: chapter || book.title, artist: book.authors.join(', '), album: book.title, artwork })
  }
  const known = art.path === (book.cover_path ?? null)
  put(known ? art.list : [])
  if (known || !book.cover_path) return
  // The system can't read the app's own file addresses, so hand it the picture.
  try {
    const blob = await (await fetch(api.fileUrl(book.cover_path))).blob()
    if (art.url) URL.revokeObjectURL(art.url)
    const url = URL.createObjectURL(blob)
    art = { path: book.cover_path, url, list: [{ src: url, type: blob.type || undefined }] }
    if (shown?.startsWith(`${book.id}:`)) sessionBook(book, shown.slice(shown.indexOf(':') + 1))
  } catch { /* no picture, then */ }
}

export function sessionState(st) {
  if (!ms) return
  ms.playbackState = st.playing ? 'playing' : 'paused'
  try {
    ms.setPositionState?.({ duration: st.durationMs / 1000, position: Math.min(st.positionMs, st.durationMs) / 1000, playbackRate: st.speed })
  } catch { /* a length of zero while loading */ }
}

export function sessionClear() {
  if (!ms) return
  shown = null
  ms.metadata = null
  ms.playbackState = 'none'
  try { ms.setPositionState?.() } catch {}
}
