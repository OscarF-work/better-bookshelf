// Thin wrappers over Tauri commands and plugins (window.__TAURI__ global).
const T = window.__TAURI__
const invoke = (cmd, args) => T.core.invoke(cmd, args)

export const api = {
  info: () => invoke('library_info'),
  listBooks: query => invoke('list_books', { query }),
  getBook: id => invoke('get_book', { id }),
  updateMetadata: (id, patch) => invoke('update_metadata', { id, patch }),
  setCustomCover: (id, path) => invoke('set_custom_cover', { id, path }),
  clearCustomCover: id => invoke('clear_custom_cover', { id }),
  deleteBook: id => invoke('delete_book', { id }),
  /** `at` (epoch ms): when the place was reached, if not now. It is then only
      saved over an older one. Resolves to whether it was saved. */
  setProgress: (id, progress, { at, finished } = {}) => invoke('set_progress', { id, progress, at: at ?? null, finished: finished ?? null }),
  markOpened: id => invoke('mark_opened', { id }),
  allTags: () => invoke('all_tags'),
  shelves: () => invoke('shelves_list'),
  shelfCreate: (name, color, parent) => invoke('shelf_create', { name, color: color ?? null, parent: parent ?? null }),
  shelfPlace: (id, parent, before) => invoke('shelf_place', { id, parent: parent ?? null, before: before ?? null }),
  setSeries: entries => invoke('books_set_series', { entries }),
  shelfRename: (id, name) => invoke('shelf_rename', { id, name }),
  shelfSetColor: (id, color) => invoke('shelf_set_color', { id, color: color ?? null }),
  shelfDelete: id => invoke('shelf_delete', { id }),
  shelvesReorder: ids => invoke('shelves_reorder', { ids }),
  shelfAdd: (shelfId, bookIds) => invoke('shelf_add_books', { shelfId, bookIds }),
  shelfRemove: (shelfId, bookIds) => invoke('shelf_remove_books', { shelfId, bookIds }),
  shelfMove: (from, to, bookIds) => invoke('shelf_move_books', { from, to, bookIds }),
  setHidden: (bookIds, hidden) => invoke('books_set_hidden', { bookIds, hidden }),
  setFinished: (bookIds, finished) => invoke('books_set_finished', { bookIds, finished }),
  addTag: (bookIds, tag) => invoke('books_add_tag', { bookIds, tag }),
  removeTag: (bookIds, tag) => invoke('books_remove_tag', { bookIds, tag }),
  deleteBooks: bookIds => invoke('books_delete', { bookIds }),
  importPaths: paths => invoke('import_paths', { paths }),
  importUri: (uri, name) => invoke('import_uri', { uri, name }),
  importAudioUris: items => invoke('import_audio_uris', { items }),
  audioInfo: id => invoke('audio_info', { id }),
  /** A command of the native audiobook player (Android). */
  audiobook: (cmd, args) => invoke(`plugin:audiobook|${cmd}`, args),
  onAudiobookState: cb => T.core.addPluginListener('audiobook', 'state', cb),
  onImportProgress: cb => T.event.listen('import-progress', e => cb(e.payload)),
  takePendingOpen: () => invoke('take_pending_open'),
  onOpenBook: cb => T.event.listen('open-book', e => cb(e.payload)),
  onDragDrop: cb => T.webview.getCurrentWebview().onDragDropEvent(e => cb(e.payload)),
  fileUrl: path => T.core.convertFileSrc(path),
  pickFiles: extensions => T.dialog.open({
    multiple: true,
    filters: extensions?.length ? [{ name: 'Books and audiobooks', extensions }] : undefined,
  }),
  pickCover: () => T.dialog.open({ multiple: false, filters: [{ name: 'PNG or JPEG image', extensions: ['png', 'jpg', 'jpeg'] }] }),
  pickFolder: () => T.dialog.open({ directory: true }),
  sources: () => invoke('sources_list'),
  sourceSaveSettings: (id, values) => invoke('source_save_settings', { id, values }),
  sourceAddCatalog: (name, url, username, password) => invoke('source_add_catalog', { name, url, username, password }),
  sourceInstall: path => invoke('source_install', { path }),
  sourceRemove: id => invoke('source_remove', { id }),
  sourceBrowse: (id, url) => invoke('source_browse', { id, url: url ?? null }),
  sourceSearch: (id, query) => invoke('source_search', { id, query }),
  sourceDownload: (id, url, title, mime) => invoke('source_download', { id, url, title, mime }),
  sourceThumbnail: (id, url) => invoke('source_thumbnail', { id, url }),
  pickManifest: () => T.dialog.open({ multiple: false, filters: isAndroidUA() ? undefined : [{ name: 'Source extension', extensions: ['json'] }] }),
  confirm: (msg, title) => T.dialog.ask(msg, { title, kind: 'warning' }),
  annotations: bookId => invoke('annotations_list', { bookId }),
  saveAnnotation: (bookId, annotation) => invoke('annotation_save', { bookId, annotation }),
  deleteAnnotation: (bookId, id) => invoke('annotation_delete', { bookId, id }),
  pickSavePath: (defaultPath) => T.dialog.save({ defaultPath, filters: [{ name: 'Markdown', extensions: ['md'] }] }),
  exportText: (path, contents) => invoke('export_text', { path, contents }),
  lookup: (query, lang) => invoke('lookup', { query, lang: lang ?? null }),
  openReference: url => invoke('open_reference_page', { url }),
  toggleFullscreen: async () => {
    const w = T.window?.getCurrentWindow?.()
    if (!w) return
    await w.setFullscreen(!(await w.isFullscreen()))
  },
  syncStatus: () => invoke('sync_status'),
  syncNow: () => invoke('sync_now'),
  syncConnectWebdav: (url, user, password, deviceName) => invoke('sync_connect_webdav', { url, user, password, deviceName }),
  syncConnectGdrive: deviceName => invoke('sync_connect_gdrive', { deviceName }),
  syncConnectFolder: (path, deviceName) => invoke('sync_connect_folder', { path, deviceName }),
  syncDisconnect: () => invoke('sync_disconnect'),
  syncSetBooks: on => invoke('sync_set_books', { on }),
  onSyncFiles: cb => T.event.listen('sync-files', e => cb(e.payload)),
  syncSetDeviceName: name => invoke('sync_set_device_name', { name }),
  onSyncStarted: cb => T.event.listen('sync-started', () => cb()),
  onSyncDone: cb => T.event.listen('sync-done', e => cb(e.payload)),
  onSyncError: cb => T.event.listen('sync-error', e => cb(e.payload)),
  appVersion: () => T.app.getVersion(),
  updateCheck: () => invoke('update_check'),
  updateInstall: () => invoke('update_install'),
  onUpdateProgress: cb => T.event.listen('update-progress', e => cb(e.payload)),
}

function isAndroidUA() { return /android/i.test(navigator.userAgent) }
export const isAndroid = isAndroidUA()
export const isIOS = /iphone|ipad|ipod/i.test(navigator.userAgent)
  || (/macintosh/i.test(navigator.userAgent) && navigator.maxTouchPoints > 1)
export const isMobile = isAndroid || isIOS
