// Thin wrappers over Tauri commands and plugins (window.__TAURI__ global).
const T = window.__TAURI__
const invoke = (cmd, args) => T.core.invoke(cmd, args)

export const api = {
  info: () => invoke('library_info'),
  listBooks: query => invoke('list_books', { query }),
  getBook: id => invoke('get_book', { id }),
  updateMetadata: (id, patch) => invoke('update_metadata', { id, patch }),
  deleteBook: id => invoke('delete_book', { id }),
  setProgress: (id, progress) => invoke('set_progress', { id, progress }),
  markOpened: id => invoke('mark_opened', { id }),
  allTags: () => invoke('all_tags'),
  importPaths: paths => invoke('import_paths', { paths }),
  importUri: (uri, name) => invoke('import_uri', { uri, name }),
  onImportProgress: cb => T.event.listen('import-progress', e => cb(e.payload)),
  takePendingOpen: () => invoke('take_pending_open'),
  onOpenBook: cb => T.event.listen('open-book', e => cb(e.payload)),
  onDragDrop: cb => T.webview.getCurrentWebview().onDragDropEvent(e => cb(e.payload)),
  fileUrl: path => T.core.convertFileSrc(path),
  pickFiles: extensions => T.dialog.open({
    multiple: true,
    filters: extensions?.length ? [{ name: 'Books', extensions }] : undefined,
  }),
  pickFolder: () => T.dialog.open({ directory: true }),
  confirm: (msg, title) => T.dialog.ask(msg, { title, kind: 'warning' }),
}

export const isAndroid = /android/i.test(navigator.userAgent)
export const isIOS = /iphone|ipad|ipod/i.test(navigator.userAgent)
  || (/macintosh/i.test(navigator.userAgent) && navigator.maxTouchPoints > 1)
export const isMobile = isAndroid || isIOS
