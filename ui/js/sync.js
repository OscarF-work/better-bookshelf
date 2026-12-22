// Cross-device sync: the "Sync" link in the sidebar, its settings dialog, and
// when syncs run. The Rust side does the work (src-tauri/src/sync.rs and
// crates/library-core/src/sync); syncs run on start-up, every few minutes,
// when the app comes back to the front, and after closing a book.
import { api, isAndroid } from './api.js'
import { $, h, toast, pct } from './util.js'
import { currentBookId, goToLocation } from './reader.js'
import { closeButton } from './menu.js'
import { loadedAudioId, audioMoved, audioSynced } from './player.js'

const EVERY = 5 * 60 * 1000
const MIN_GAP = 45 * 1000
let status = null
let lastRun = 0
let running = false
let onChanged = () => {}
let filesLine = null

const ago = iso => {
  if (!iso) return 'never'
  const s = Math.max(0, (Date.now() - new Date(iso).getTime()) / 1000)
  if (s < 60) return 'just now'
  if (s < 3600) return `${Math.round(s / 60)} min ago`
  if (s < 86400) return `${Math.round(s / 3600)} h ago`
  return new Date(iso).toLocaleDateString()
}

function guessDeviceName() {
  const ua = navigator.userAgent
  if (/android/i.test(ua)) return /mobile/i.test(ua) ? 'Android phone' : 'Android tablet'
  if (/windows/i.test(ua)) return 'Windows PC'
  if (/macintosh|mac os/i.test(ua)) return 'Mac'
  if (/linux/i.test(ua)) return 'Linux PC'
  return 'My device'
}

function renderLink() {
  const btn = $('#sync-btn')
  if (!btn) return
  if (!status || status.kind === 'none') btn.textContent = 'Sync: off'
  else if (running && filesLine) btn.textContent = filesLine
  else if (running) btn.textContent = 'Syncing…'
  else if (status.last_error) btn.textContent = 'Sync: needs attention'
  else btn.textContent = `Synced ${ago(status.last_sync)}`
  btn.classList.toggle('warn', !!status?.last_error)
}

async function loadStatus() {
  try { status = await api.syncStatus() } catch (e) { console.warn('sync status', e) }
  renderLink()
}

/** Run a sync unless one ran very recently. `force` skips that check. */
export async function syncSoon(force = false) {
  if (!status || status.kind === 'none' || running) return
  if (!force && Date.now() - lastRun < MIN_GAP) return
  lastRun = Date.now()
  try { await api.syncNow() } catch { /* reported through the sync-error event */ }
}

function onDone(report) {
  running = false
  filesLine = null
  loadStatus()
  const f = report.files
  if (report.received > 0 || f?.downloaded > 0) onChanged()
  if (report.received > 0) audioSynced()
  if (f?.downloaded > 0) toast(`Added ${f.downloaded === 1 ? 'a book' : `${f.downloaded} books`} from your other devices.`)
  if (f?.failed?.length) {
    console.warn('book file sync', f.failed)
    toast(`${f.failed.length === 1 ? 'A book' : `${f.failed.length} books`} didn't sync: ${f.failed[0]}`, 8000)
  }
  const open = currentBookId()
  for (const m of report.progress_moves) {
    if (m.book_id === loadedAudioId()) audioMoved(m)
    else if (m.book_id === open) {
      if (m.to_location) {
        toast(`You read further on ${m.device}: ${pct(m.to)}.`, 9000, { label: 'Go there', run: () => goToLocation(m.to_location, m.to) })
      }
    } else if (m.from != null && m.to != null && m.to < m.from - 0.005 && m.from_location) {
      // Another device moved this book back: offer to keep this device's place.
      toast(`“${m.title}” is now at ${pct(m.to)} from ${m.device}. You were at ${pct(m.from)}.`, 9000, {
        label: 'Keep my place',
        run: async () => {
          await api.setProgress(m.book_id, { location: m.from_location, fraction: m.from })
          onChanged()
          syncSoon(true)
        },
      })
    }
  }
}

// ---------- Settings dialog ----------

function openDialog() {
  $('#sidebar')?.classList.remove('open')
  const close = () => { dlg.remove(); document.removeEventListener('keydown', onKey, true) }
  const onKey = e => { if (e.key === 'Escape') { e.stopImmediatePropagation(); close() } }
  const body = h('div', {})
  const dlg = h('div', { class: 'modal lib-modal', role: 'dialog', 'aria-modal': 'true', 'aria-label': 'Sync' },
    h('div', { class: 'modal-card sync-dialog' }, closeButton(close), h('h3', {}, 'Sync between devices'), body))
  dlg.addEventListener('pointerdown', e => { if (e.target === dlg) close() })
  document.addEventListener('keydown', onKey, true)
  document.body.append(dlg)
  const draw = () => body.replaceChildren(...(status?.kind && status.kind !== 'none' ? connectedView(draw, close) : setupView(draw)))
  draw()
}

function connectedView(redraw, close) {
  const where = status.kind === 'webdav'
    ? `WebDAV: ${status.target}${status.user ? ` (${status.user})` : ''}`
    : status.kind === 'gdrive'
      ? 'Google Drive (a hidden app folder; manage it in Drive under Settings › Manage apps)'
      : `Folder: ${status.target}`
  const nameInput = h('input', { type: 'text', value: status.device_name, maxlength: 60 })
  const others = status.devices.length
    ? h('ul', { class: 'sync-devices' }, status.devices.map(d => h('li', {}, d.name)))
    : h('p', { class: 'muted small' }, 'No other devices yet. Connect Better Bookshelf on your other devices to the same place.')
  const books = h('input', { type: 'checkbox', checked: status.books || null })
  books.onchange = async () => {
    try {
      status = await api.syncSetBooks(books.checked)
      if (books.checked) syncSoon(true)
    } catch (e) { toast(String(e), 5000); books.checked = !books.checked }
  }
  const now = h('button', {
    class: 'primary',
    onclick: async () => {
      now.disabled = true
      now.textContent = 'Syncing…'
      await syncSoon(true)
      await loadStatus()
      redraw()
    },
  }, 'Sync now')
  return [
    h('p', {}, status.last_error
      ? h('span', { class: 'field-msg' }, `Last sync failed: ${status.last_error}`)
      : `Last synced ${ago(status.last_sync)}.`),
    h('p', { class: 'muted small' }, where),
    h('label', { class: 'field-label' }, 'This device is called', nameInput,
      h('small', {}, 'Shown on your other devices, for example “You read further on Pixel”.')),
    h('p', { class: 'field-label' }, 'Other devices'),
    others,
    h('label', { class: 'row sync-books' }, books, h('span', {}, 'Also sync book files',
      h('small', {}, 'Books you add on one device appear on the others. Uses space in your storage; books you remove from this device are not downloaded again. Audiobooks are too large to copy this way: add their files on each device, and your place in them still syncs.'))),
    h('p', { class: 'muted small' }, 'Synced: your place in books and audiobooks, highlights, notes, bookmarks, shelves, series, finished and hidden books, and edited book details. Removing a book from one device leaves it on the others.'),
    h('div', { class: 'modal-actions' },
      h('button', {
        class: 'danger-link',
        onclick: async () => {
          if (!(await api.confirm('Stop syncing this device? Your library stays as it is, and you can connect again later.', 'Turn off sync'))) return
          status = await api.syncDisconnect()
          renderLink()
          redraw()
        },
      }, 'Turn off sync'),
      h('span', { style: { flex: 1 } }),
      h('button', {
        onclick: async () => {
          const n = nameInput.value.trim()
          if (n && n !== status.device_name) {
            try { await api.syncSetDeviceName(n) } catch (e) { toast(String(e), 5000); return }
            await loadStatus()
          }
          close()
        },
      }, 'Done'),
      now),
  ]
}

function setupView(redraw) {
  let mode = status?.gdrive_supported ? 'gdrive' : 'webdav'
  const msg = h('p', { class: 'field-msg' })
  const name = h('input', { type: 'text', value: status?.device_name && status.device_name !== 'This device' ? status.device_name : guessDeviceName(), maxlength: 60 })
  const url = h('input', { type: 'url', placeholder: 'https://cloud.example.com/remote.php/dav/files/you/Better Bookshelf', autocomplete: 'off' })
  const user = h('input', { type: 'text', autocomplete: 'username' })
  const pass = h('input', { type: 'password', autocomplete: 'current-password' })
  const folder = h('input', { type: 'text', readonly: true, placeholder: 'No folder chosen' })
  const gdriveFields = h('div', { hidden: mode !== 'gdrive' },
    h('p', { class: 'muted small' }, 'Sign in with Google in your browser. Better Bookshelf can only see the files it makes, in a hidden folder that doesn’t clutter your Drive. They count towards your Google storage.'))
  const webdavFields = h('div', { hidden: mode !== 'webdav' },
    h('label', { class: 'field-label' }, 'Folder address (WebDAV)', url,
      h('small', {}, 'Nextcloud: Files › Settings (bottom left) › WebDAV, plus a folder name. Koofr, Synology, ownCloud and others work too. The folder is created if it doesn’t exist.')),
    h('label', { class: 'field-label' }, 'User name', user),
    h('label', { class: 'field-label' }, 'Password', pass,
      h('small', {}, 'Use an app password if your service offers one. It is stored only on this device.')))
  const folderFields = h('div', { hidden: true },
    h('label', { class: 'field-label' }, 'A folder that Dropbox, OneDrive, iCloud Drive or Syncthing keeps in sync',
      h('div', { class: 'row' }, folder, h('button', {
        type: 'button',
        onclick: async () => {
          const p = await api.pickFolder()
          if (p) folder.value = Array.isArray(p) ? p[0] : p
        },
      }, 'Choose…')),
      h('small', {}, 'Sync files go in a “Better Bookshelf” folder inside it. Pick the same cloud folder on your other computers.')))
  const modes = [
    status?.gdrive_supported && 'gdrive',
    'webdav',
    status?.folder_supported && !isAndroid && 'folder',
  ].filter(Boolean)
  const label = { gdrive: 'Google Drive', webdav: 'WebDAV server', folder: 'Cloud folder' }
  const tabs = modes.length > 1
    ? h('div', { class: 'seg sync-tabs', role: 'group', 'aria-label': 'Where to sync' },
      modes.map(m => h('button', {
        type: 'button',
        class: m === mode ? 'active' : null,
        onclick: e => {
          mode = m
          for (const b of e.target.parentNode.children) b.classList.toggle('active', b === e.target)
          gdriveFields.hidden = m !== 'gdrive'
          webdavFields.hidden = m !== 'webdav'
          folderFields.hidden = m !== 'folder'
          go.textContent = m === 'gdrive' ? 'Sign in with Google' : 'Connect'
          msg.textContent = ''
        },
      }, label[m])))
    : null
  const go = h('button', { type: 'submit', class: 'primary' }, mode === 'gdrive' ? 'Sign in with Google' : 'Connect')
  const form = h('form', {
    onsubmit: async e => {
      e.preventDefault()
      msg.textContent = ''
      const device = name.value.trim() || guessDeviceName()
      go.disabled = true
      go.textContent = mode === 'gdrive' ? 'Sign in in your browser, then come back here…' : 'Connecting…'
      try {
        if (mode === 'gdrive') {
          status = await api.syncConnectGdrive(device)
        } else if (mode === 'webdav') {
          if (!url.value.trim()) throw new Error('Enter the folder address.')
          status = await api.syncConnectWebdav(url.value, user.value, pass.value, device)
        } else {
          if (!folder.value) throw new Error('Choose a folder.')
          status = await api.syncConnectFolder(folder.value, device)
        }
        renderLink()
        redraw()
        await syncSoon(true)
        await loadStatus()
        redraw()
      } catch (err) {
        msg.textContent = String(err.message ?? err)
      } finally {
        go.disabled = false
        go.textContent = mode === 'gdrive' ? 'Sign in with Google' : 'Connect'
      }
    },
  },
  h('p', { class: 'muted' }, 'Keep your place, highlights and shelves the same on every device. Everything goes to storage you choose; nothing is sent to us.'),
  tabs, gdriveFields, webdavFields, folderFields,
  h('label', { class: 'field-label' }, 'Name for this device', name),
  msg,
  h('div', { class: 'modal-actions' }, go))
  return [form]
}

/** `changed` runs when another device's changes were written into the library. */
export async function initSync({ changed }) {
  onChanged = changed
  $('#sync-btn').onclick = openDialog
  api.onSyncStarted(() => { running = true; renderLink() })
  api.onSyncDone(onDone)
  api.onSyncError(() => { running = false; filesLine = null; loadStatus() })
  api.onSyncFiles(p => {
    filesLine = `${p.action === 'upload' ? 'Uploading' : 'Downloading'} books ${p.done + 1} of ${p.total}`
    renderLink()
  })
  await loadStatus()
  syncSoon(true)
  setInterval(() => syncSoon(), EVERY)
  setInterval(renderLink, 30 * 1000)
  document.addEventListener('visibilitychange', () => { if (document.visibilityState === 'visible') syncSoon() })
}
