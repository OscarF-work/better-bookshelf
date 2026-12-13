import { initLibrary, refresh } from './library.js'
import { initReader, openBook } from './reader.js'
import { $ } from './util.js'

const showLibrary = () => {
  $('#reader-view').hidden = true
  $('#library-view').hidden = false
  refresh()
}

initReader({ close: showLibrary })
initLibrary({
  openBook: async book => {
    $('#library-view').hidden = true
    $('#reader-view').hidden = false
    if (!(await openBook(book))) showLibrary()
  },
}).catch(e => {
  document.body.textContent = `Failed to start: ${e}`
})
