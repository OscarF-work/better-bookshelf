// Look up a word or phrase: a Wiktionary definition and a Wikipedia summary,
// fetched by the app itself (book pages can't reach the internet).

import { api } from './api.js'
import { $, h } from './util.js'

let ctx
let run = 0

export function initLookup(c) {
  ctx = c
}

const note = text => h('p', { class: 'muted' }, text)

export async function lookUp(text) {
  const token = ++run
  ctx.openPanel('#lookup-panel')
  $('#lookup-word').textContent = text
  const body = $('#lookup-body')
  body.replaceChildren(note('Looking it up…'))
  const lang = (() => {
    const l = ctx.view?.book?.metadata?.language
    return (Array.isArray(l) ? l[0] : l) || ctx.book?.language || null
  })()
  let r
  try {
    r = await api.lookup(text, lang)
  } catch (e) {
    if (token !== run) return
    body.replaceChildren(note(`Couldn’t look that up: ${e}. Looking things up needs an internet connection.`))
    return
  }
  if (token !== run) return
  $('#lookup-word').textContent = r.query
  const parts = []
  for (const d of r.definitions) {
    parts.push(h('div', { class: 'pos' }, [d.part_of_speech, d.language].filter(Boolean).join(' · ')))
    parts.push(h('ol', {}, d.senses.map(s => h('li', {}, s))))
  }
  if (r.wikipedia) {
    const w = r.wikipedia
    parts.push(h('div', { class: 'wiki' },
      h('h4', {}, w.title),
      h('p', {}, w.extract),
      w.url ? h('button', { class: 'link', onclick: () => api.openReference(w.url).catch(() => {}) }, 'Read more on Wikipedia') : null))
  }
  if (!parts.length) parts.push(note(`Nothing found for “${r.query}”.`))
  if (r.warning) parts.push(note(r.warning))
  parts.push(h('p', { class: 'src' }, 'From Wiktionary and Wikipedia, shared under CC BY-SA.'))
  body.replaceChildren(...parts)
}
