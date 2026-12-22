// Read aloud with the system's voices (Web Speech API). foliate-js splits a
// section into blocks of SSML with a <mark> before each sentence; we speak one
// sentence at a time and highlight it on the page.
//
// Android's web view has no speech engine, so the button stays hidden there.

import { isAndroid } from './api.js'
import { $, toast, prefs } from './util.js'
import { pauseAudio } from './player.js'

let ctx
let supported = false
let voices = []
let run = 0 // bumps on every start/stop; stale callbacks compare against it
let state = null
let sleepTimer

export function initTTS(c) {
  ctx = c
  if (isAndroid || !('speechSynthesis' in window) || !('SpeechSynthesisUtterance' in window)) return
  const check = () => {
    voices = speechSynthesis.getVoices()
    supported = voices.length > 0
    $('#reader-tts-btn').hidden = !supported
  }
  check()
  speechSynthesis.addEventListener?.('voiceschanged', check)
  $('#reader-tts-btn').onclick = toggle
  $('#tts-play').onclick = () => (state?.paused ? resume() : pause())
  $('#tts-stop').onclick = stop
  $('#tts-prev').onclick = () => skip(-1)
  $('#tts-next').onclick = () => skip(1)
  $('#tts-rate').value = String(prefs.get('ttsRate', 1))
  $('#tts-rate').onchange = e => {
    prefs.set('ttsRate', +e.target.value)
    if (state && !state.paused) { state.utt++; speechSynthesis.cancel(); speak() }
  }
  $('#tts-sleep').onchange = e => setSleep(e.target.value)
}

export const available = () => supported
export const active = () => !!state

export function toggle() {
  if (!supported) return
  if (!state) start()
  else if (state.paused) resume()
  else pause()
}

function pickVoice(lang) {
  const l = (lang || navigator.language || 'en').toLowerCase()
  const base = l.split('-')[0]
  const match = v => v.lang?.toLowerCase().replace('_', '-')
  return voices.find(v => match(v) === l && v.default)
    ?? voices.find(v => match(v) === l)
    ?? voices.find(v => match(v)?.split('-')[0] === base && v.localService)
    ?? voices.find(v => match(v)?.split('-')[0] === base)
    ?? null
}

const bookLang = () => {
  const l = ctx.view?.book?.metadata?.language
  return (Array.isArray(l) ? l[0] : l) || ctx.book?.language || ''
}

/** Start reading at the page on screen, or at `range` if given. */
export async function start(range) {
  const v = ctx.view
  if (!v || !supported) return
  stop()
  pauseAudio() // one voice at a time
  const token = ++run
  state = { token, v, segments: [], i: 0, paused: false, utt: 0, voice: pickVoice(bookLang()), lang: bookLang() }
  $('#tts-bar').hidden = false
  $('#reader-tts-btn').classList.add('on')
  setPlaying(true)
  try {
    await v.initTTS('sentence', highlight)
  } catch (e) {
    console.warn(e)
    toast('This book can’t be read aloud.')
    stop()
    return
  }
  if (token !== run) return
  let ssml
  try {
    ssml = v.tts.from(range ?? v.lastLocation?.range)
  } catch {
    ssml = v.tts.start()
  }
  play(ssml)
}

function parse(ssml) {
  const doc = new DOMParser().parseFromString(ssml, 'application/xml')
  const segs = []
  let cur = { mark: null, text: '' }
  const walk = node => {
    for (const n of node.childNodes) {
      if (n.nodeType === Node.TEXT_NODE || n.nodeType === Node.CDATA_SECTION_NODE) cur.text += n.nodeValue
      else if (n.nodeType === Node.ELEMENT_NODE) {
        if (n.localName === 'mark') {
          segs.push(cur)
          cur = { mark: n.getAttribute('name'), text: '' }
        } else walk(n)
      }
    }
  }
  walk(doc.documentElement)
  segs.push(cur)
  return segs.map(s => ({ ...s, text: s.text.replace(/\s+/g, ' ').trim() })).filter(s => s.text)
}

function play(ssml) {
  if (!state) return
  if (!ssml) return nextSection()
  state.segments = parse(ssml)
  state.i = 0
  speak()
}

function speak() {
  const s = state
  if (!s || s.paused) return
  if (s.i >= s.segments.length) return play(s.v.tts.next())
  const seg = s.segments[s.i]
  if (seg.mark != null) {
    try { s.v.tts.setMark(seg.mark) } catch {}
  }
  const u = new SpeechSynthesisUtterance(seg.text)
  const id = ++s.utt
  u.rate = Number($('#tts-rate').value) || 1
  if (s.voice) u.voice = s.voice
  if (s.lang) u.lang = s.lang
  const next = () => {
    if (state !== s || s.utt !== id || s.paused) return
    s.i++
    speak()
  }
  u.onend = next
  u.onerror = e => {
    if (e.error === 'interrupted' || e.error === 'canceled') return
    console.warn('Speech error', e.error)
    next()
  }
  speechSynthesis.speak(u)
}

async function nextSection() {
  const s = state
  if (!s) return
  if (s.stopAtChapterEnd) {
    stop()
    toast('Stopped reading aloud at the end of the chapter')
    return
  }
  const r = s.v.renderer
  const before = r.getContents()[0]?.index
  try { await r.nextSection() } catch {}
  if (state !== s) return
  const after = r.getContents()[0]?.index
  if (after == null || after === before) {
    stop()
    return
  }
  try {
    await s.v.initTTS('sentence', highlight)
  } catch {
    stop()
    return
  }
  if (state !== s) return
  play(s.v.tts.start())
}

function skip(dir) {
  const s = state
  if (!s) return
  s.utt++
  speechSynthesis.cancel()
  const ssml = dir < 0 ? s.v.tts.prev() : s.v.tts.next()
  if (dir < 0 && !ssml) { speak(); return }
  s.paused = false
  setPlaying(true)
  play(ssml)
}

export function pause() {
  if (!state) return
  state.paused = true
  state.utt++
  speechSynthesis.cancel()
  setPlaying(false)
}

export function resume() {
  if (!state) return
  state.paused = false
  setPlaying(true)
  speak()
}

export function stop() {
  run++
  const s = state
  state = null
  clearTimeout(sleepTimer)
  $('#tts-sleep').value = '0'
  if ('speechSynthesis' in window) speechSynthesis.cancel()
  $('#tts-bar').hidden = true
  $('#reader-tts-btn').classList.remove('on')
  if (s) clearHighlight(s.v)
}

function setPlaying(on) {
  const b = $('#tts-play')
  b.classList.toggle('paused', !on)
  b.setAttribute('aria-label', on ? 'Pause' : 'Resume')
}

function setSleep(value) {
  clearTimeout(sleepTimer)
  if (!state) return
  state.stopAtChapterEnd = value === 'chapter'
  const min = Number(value)
  if (min > 0) {
    sleepTimer = setTimeout(() => {
      stop()
      toast('Sleep timer: stopped reading aloud')
    }, min * 60_000)
  }
}

function highlight(range) {
  const s = state
  if (!s) return
  s.v.renderer.scrollToAnchor?.(range, true)
  const win = range.startContainer?.ownerDocument?.defaultView
  try {
    if (win?.CSS?.highlights && win.Highlight) win.CSS.highlights.set('bb-tts', new win.Highlight(range))
  } catch {}
}

function clearHighlight(v) {
  for (const { doc } of v?.renderer?.getContents?.() ?? []) {
    try { doc.defaultView.CSS.highlights.delete('bb-tts') } catch {}
  }
}
