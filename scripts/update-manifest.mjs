// Write dist/latest.json, the manifest the in-app updater reads, from the
// signed update bundles in dist/. Run by the release workflow's publish job
// before the files are attached to the release; needs GH_REPO (owner/name).
//
// The app reads the newest published release's copy at
// https://github.com/<repo>/releases/latest/download/latest.json, so the
// manifest only takes effect once the draft release is published.
//
// Format: https://v2.tauri.app/plugin/updater/#static-json-file
// Each download URL points at this release's own asset; the signature is the
// contents of the matching .sig file written by `tauri build` with
// TAURI_SIGNING_PRIVATE_KEY set. The app checks it against the public key in
// src-tauri/tauri.conf.json before installing anything.

import { readFile, readdir, writeFile } from 'node:fs/promises'
import { join } from 'node:path'

const { GH_REPO } = process.env
const DIST = process.argv[2] ?? 'dist'

function fail(msg) {
  console.error(`::error::${msg}`)
  process.exit(1)
}

if (!/^[\w.-]+\/[\w.-]+$/.test(GH_REPO ?? '')) fail('GH_REPO must be set')

const conf = JSON.parse(await readFile('src-tauri/tauri.conf.json', 'utf8'))
const version = conf.version
if (!/^\d+\.\d+\.\d+([.-][0-9A-Za-z.-]+)?$/.test(version)) fail(`unexpected version '${version}'`)
const tag = `v${version}`

// Updater targets ({os}-{arch} and {os}-{arch}-{installer}) for each kind of
// signed bundle. The app looks for its own installer type first, then the
// plain {os}-{arch} entry. All builds are x86_64 except macOS, which is one
// universal build that serves both architectures.
const KINDS = [
  { test: n => n.endsWith('-setup.exe'), targets: ['windows-x86_64-nsis', 'windows-x86_64'] },
  { test: n => n.endsWith('.msi'), targets: ['windows-x86_64-msi'] },
  {
    test: n => n.endsWith('.app.tar.gz'),
    targets: ['darwin-aarch64-app', 'darwin-aarch64', 'darwin-x86_64-app', 'darwin-x86_64'],
    anyArch: true,
  },
  { test: n => n.endsWith('.AppImage'), targets: ['linux-x86_64-appimage', 'linux-x86_64'] },
  { test: n => n.endsWith('.deb'), targets: ['linux-x86_64-deb'] },
  { test: n => n.endsWith('.rpm'), targets: ['linux-x86_64-rpm'] },
]
const REQUIRED = ['windows-x86_64', 'darwin-aarch64', 'darwin-x86_64', 'linux-x86_64']

const names = await readdir(DIST)
if (names.includes('latest.json')) fail(`${DIST}/latest.json already exists`)

const platforms = {}
for (const sigName of names.filter(n => n.endsWith('.sig'))) {
  const name = sigName.slice(0, -'.sig'.length)
  if (!names.includes(name)) fail(`${sigName} has no matching ${name}`)
  const kind = KINDS.find(k => k.test(name))
  if (!kind) fail(`don't know which platform ${name} updates`)
  if (!kind.anyArch && !/(x64|amd64|x86_64)/.test(name)) fail(`${name} isn't an x86_64 build`)
  const signature = (await readFile(join(DIST, sigName), 'utf8')).trim()
  if (!/^[A-Za-z0-9+/=]+$/.test(signature)) fail(`${sigName} doesn't look like a signature`)
  // The publisher uploads with spaces turned into dots; the URL must match.
  const asset = name.replace(/ /g, '.')
  const url = `https://github.com/${GH_REPO}/releases/download/${tag}/${encodeURIComponent(asset)}`
  for (const target of kind.targets) {
    if (platforms[target]) fail(`two bundles for ${target}: ${platforms[target].url} and ${url}`)
    platforms[target] = { signature, url }
  }
}

const missing = REQUIRED.filter(t => !platforms[t])
if (missing.length) {
  fail(`no signed update bundle for ${missing.join(', ')}. Is the TAURI_SIGNING_PRIVATE_KEY secret set?`)
}

const manifest = {
  version,
  notes: `See what's new in ${tag}: https://github.com/${GH_REPO}/releases/tag/${tag}`,
  pub_date: new Date().toISOString().replace(/\.\d+Z$/, 'Z'),
  platforms,
}
await writeFile(join(DIST, 'latest.json'), JSON.stringify(manifest, null, 2) + '\n')
console.log(`wrote ${DIST}/latest.json for ${tag}: ${Object.keys(platforms).sort().join(', ')}`)
