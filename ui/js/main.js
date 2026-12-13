import { initLibrary, refresh } from './library.js'
import { initReader, openBook } from './reader.js'
import { initSources } from './sources.js'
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
    // null means superseded by Back or another book: leave the view alone.
    if ((await openBook(book)) === false) showLibrary()
  },
}).then(() => initSources({ onImported: refresh })).catch(e => {
  document.body.textContent = `Failed to start: ${e}`
})
