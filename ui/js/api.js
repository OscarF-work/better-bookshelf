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
  importBytes: (name, bytes) => invoke('import_bytes', { name, bytes: Array.from(bytes) }),
  onImportProgress: cb => T.event.listen('import-progress', e => cb(e.payload)),
  onDragDrop: cb => T.webview.getCurrentWebview().onDragDropEvent(e => cb(e.payload)),
  fileUrl: path => T.core.convertFileSrc(path),
  pickFiles: extensions => T.dialog.open({
    multiple: true,
    filters: [{ name: 'Books', extensions }],
  }),
  pickFolder: () => T.dialog.open({ directory: true }),
  confirm: (msg, title) => T.dialog.ask(msg, { title, kind: 'warning' }),
  readFile: path => T.fs.readFile(path),
}

export const isAndroid = /android/i.test(navigator.userAgent)
