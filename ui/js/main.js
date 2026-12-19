import { initLibrary, refresh } from './library.js'
import { initReader, openBook } from './reader.js'
import { initSources } from './sources.js'
import { initUpdates } from './updates.js'
import { initSync, syncSoon } from './sync.js'
import { initSettings, applyAppearance } from './settings.js'
import { $ } from './util.js'

// Theme and fonts first, so the library never flashes in the default colours.
applyAppearance()

const showLibrary = () => {
  $('#reader-view').hidden = true
  $('#library-view').hidden = false
  refresh()
  // Share where you got to with your other devices.
  syncSoon(true)
}

initReader({ close: showLibrary })
initLibrary({
  openBook: async book => {
    $('#library-view').hidden = true
    $('#reader-view').hidden = false
    // null means superseded by Back or another book: leave the view alone.
    if ((await openBook(book)) === false) showLibrary()
  },
}).then(() => { initSettings() }).then(() => initSources({ onImported: refresh })).then(() => {
  // Sync is optional too.
  initSync({ changed: () => { if (!$('#library-view').hidden) refresh() } }).catch(e => console.warn('sync unavailable', e))
  // Updates are optional; a failure here must not stop the app.
  initUpdates().catch(e => console.warn('updates unavailable', e))
}).catch(e => {
  document.body.textContent = `Failed to start: ${e}`
})
