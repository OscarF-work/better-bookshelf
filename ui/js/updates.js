// Update checks: a quiet check at most once a day after start-up, plus the
// "Check for updates" link in the sidebar. The Rust side does the work (see
// src-tauri/src/updates.rs): desktop downloads, verifies and installs the new
// version, then restarts; Android opens the new APK in the browser.
import { api } from './api.js'
import { $, prefs, toast } from './util.js'

const DAY = 24 * 60 * 60 * 1000
let found = null
let busy = false

function showBar(text, { go, later = true } = {}) {
  $('#update-text').textContent = text
  $('#update-go').hidden = !go
  if (go) $('#update-go').textContent = go
  $('#update-later').hidden = !later
  $('#update-bar').hidden = false
}

async function check(manual) {
  if (busy) return
  busy = true
  const link = $('#check-updates')
  link.disabled = true
  link.textContent = 'Checking…'
  try {
    found = await api.updateCheck()
    prefs.set('updates.lastCheck', Date.now())
    if (found) {
      showBar(`Better Bookshelf ${found.version} is available (you have ${found.current_version}).`, {
        go: found.in_place ? 'Update and restart' : 'Download update',
      })
    } else if (manual) {
      toast("You're on the latest version.")
    }
  } catch (e) {
    if (manual) toast(`Couldn't check for updates: ${e}`, 6000)
    else console.warn('update check failed', e)
  } finally {
    busy = false
    link.disabled = false
    link.textContent = 'Check for updates'
  }
}

async function install() {
  if (!found || busy) return
  busy = true
  try {
    if (found.in_place) {
      showBar(`Downloading ${found.version}…`, { later: false })
      // On success the app restarts (on Windows the installer takes over), so
      // this only returns on failure.
      await api.updateInstall()
    } else {
      await api.updateInstall()
      showBar(`When the download finishes, open it to install ${found.version}. Your library stays as it is.`)
    }
  } catch (e) {
    showBar(`The update didn't install: ${e}`, { go: 'Try again' })
  } finally {
    busy = false
  }
}

export async function initUpdates() {
  $('#app-version').textContent = `Version ${await api.appVersion()}`
  $('#check-updates').addEventListener('click', () => check(true))
  $('#update-go').addEventListener('click', install)
  $('#update-later').addEventListener('click', () => ($('#update-bar').hidden = true))
  api.onUpdateProgress(({ downloaded, total }) => {
    const done = total ? ` ${Math.min(100, Math.round((downloaded / total) * 100))}%` : ''
    showBar(`Downloading ${found?.version ?? 'update'}…${done}`, { later: false })
  })
  if (Date.now() - prefs.get('updates.lastCheck', 0) > DAY) setTimeout(() => check(false), 5000)
}
