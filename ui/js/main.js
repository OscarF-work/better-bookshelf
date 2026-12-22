import { initLibrary, refresh, showDetails } from './library.js'
import { initReader, openBook, closeBook } from './reader.js'
import { initPlayer, openAudiobook, coverPlayer } from './player.js'
import { isAudio } from './books.js'
import { initSources } from './sources.js'
import { initUpdates } from './updates.js'
import { initSync, syncSoon } from './sync.js'
import { initSettings, applyAppearance } from './settings.js'
import { $, toast } from './util.js'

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
// Before the library, which may open a book the app was started with.
const playerReady = initPlayer({
  hideOthers: () => { $('#library-view').hidden = true },
  showLibrary: () => { $('#library-view').hidden = false; refresh() },
  refresh: () => { if (!$('#library-view').hidden) refresh() },
  details: id => showDetails(id).catch(e => toast(`Could not open the details: ${e}`)),
  sync: syncSoon,
}).catch(e => console.warn('audiobook player unavailable', e))

initLibrary({
  openBook: async book => {
    if (isAudio(book)) {
      // Closing the book on screen saves its place and shows the library first.
      if (!$('#reader-view').hidden) await closeBook()
      await openAudiobook(book)
      return
    }
    coverPlayer()
    $('#library-view').hidden = true
    $('#reader-view').hidden = false
    // null means superseded by Back or another book: leave the view alone.
    if ((await openBook(book)) === false) showLibrary()
  },
}).then(() => { initSettings() }).then(() => initSources({ onImported: refresh })).then(() => {
  // What the audiobook player saved while the app was closed goes in before
  // syncing, but a slow player mustn't hold up the rest for long.
  return Promise.race([playerReady, new Promise(r => setTimeout(r, 3000))])
}).then(() => {
  // Sync is optional too.
  initSync({ changed: () => { if (!$('#library-view').hidden) refresh() } }).catch(e => console.warn('sync unavailable', e))
  // Updates are optional; a failure here must not stop the app.
  initUpdates().catch(e => console.warn('updates unavailable', e))
}).catch(e => {
  document.body.textContent = `Failed to start: ${e}`
})
