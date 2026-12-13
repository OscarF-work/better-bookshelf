// Attach the built installers in dist/ to the draft GitHub release for the
// app's version, pinned to the commit that was built. Run by the release
// workflow's publish job; needs GH_TOKEN, GH_REPO (owner/name) and SHA.
//
// Every API call is checked. Immediately before each change (re-targeting the
// draft, deleting each old file, uploading each new one) the script re-reads
// the release and the tag and stops if the release was published or the tag
// moved. A change made by hand in the instant between a check and its write
// can't be detected; see the README.

import { readFile, readdir, stat } from 'node:fs/promises'
import { basename, join } from 'node:path'

const { GH_TOKEN, GH_REPO, SHA } = process.env
const API = process.env.GH_API_URL ?? 'https://api.github.com'
const DIST = process.argv[2] ?? 'dist'

function fail(msg) {
  console.error(`::error::${msg}`)
  process.exit(1)
}

if (!GH_TOKEN || !/^[\w.-]+\/[\w.-]+$/.test(GH_REPO ?? '') || !/^[0-9a-f]{40}$/.test(SHA ?? '')) {
  fail('GH_TOKEN, GH_REPO and SHA must be set')
}

async function gh(method, path, { body, ok = [200], raw, contentType } = {}) {
  const url = /^https?:\/\//.test(path) ? path : `${API}${path}`
  const res = await fetch(url, {
    method,
    headers: {
      authorization: `Bearer ${GH_TOKEN}`,
      accept: 'application/vnd.github+json',
      'x-github-api-version': '2022-11-28',
      ...(contentType ? { 'content-type': contentType } : body ? { 'content-type': 'application/json' } : {}),
    },
    body: raw ?? (body ? JSON.stringify(body) : undefined),
  })
  if (!ok.includes(res.status)) {
    fail(`${method} ${url.split('?')[0]} answered ${res.status}: ${(await res.text()).slice(0, 300)}`)
  }
  return { status: res.status, data: res.status === 204 || res.status === 404 ? null : await res.json() }
}

async function all(path) {
  const out = []
  for (let page = 1; ; page++) {
    const sep = path.includes('?') ? '&' : '?'
    const { data } = await gh('GET', `${path}${sep}per_page=100&page=${page}`)
    out.push(...data)
    if (data.length < 100) return out
  }
}

const conf = JSON.parse(await readFile('src-tauri/tauri.conf.json', 'utf8'))
const version = conf.version
if (!/^\d+\.\d+\.\d+([.-][0-9A-Za-z.-]+)?$/.test(version)) fail(`unexpected version '${version}'`)
const tag = `v${version}`
const repo = `/repos/${GH_REPO}`

/** The commit the tag points at, or null if there is no tag. */
async function tagCommit() {
  const { status, data } = await gh('GET', `${repo}/git/ref/tags/${encodeURIComponent(tag)}`, { ok: [200, 404] })
  if (status === 404) return null
  let obj = data.object
  while (obj.type === 'tag') {
    obj = (await gh('GET', `${repo}/git/tags/${obj.sha}`)).data.object
  }
  return obj.sha
}

/** Stop unless the release is still a draft and the tag, if any, is this build. */
async function verify(id, step) {
  const { data } = await gh('GET', `${repo}/releases/${id}`)
  if (!data.draft) fail(`${tag} is published (seen before ${step}); not touching it`)
  if (step !== 're-targeting' && data.tag_name !== tag) fail(`release ${id} is now tagged ${data.tag_name}, expected ${tag}`)
  const at = await tagCommit()
  if (at && at !== SHA) fail(`tag ${tag} points at ${at}, not this build (${SHA})`)
  return data
}

const files = []
for (const name of await readdir(DIST)) {
  const p = join(DIST, name)
  if ((await stat(p)).isFile()) files.push(p)
}
if (!files.length) fail(`no files in ${DIST}`)

const releases = await all(`${repo}/releases`)
// A draft whose tag name was lost (GitHub resets it on some edits) is found by
// its title; the PATCH below gives it the tag name back.
let release =
  releases.find(r => r.tag_name === tag) ??
  releases.find(r => r.draft && r.name === `Better Bookshelf v${version}` && r.tag_name.startsWith('untagged-'))
if (!release) {
  const at = await tagCommit()
  if (at && at !== SHA) fail(`tag ${tag} points at ${at}, not this build (${SHA})`)
  release = (await gh('POST', `${repo}/releases`, {
    ok: [201],
    body: {
      tag_name: tag,
      target_commitish: SHA,
      name: `Better Bookshelf v${version}`,
      body: 'Download the installer for your platform below. Windows: .exe (or .msi). macOS: .dmg. Linux: .AppImage, .deb or .rpm. Android: .apk.',
      draft: true,
    },
  })).data
  console.log(`created draft ${tag} (${release.id})`)
}
const id = release.id

// Read everything that can fail before changing anything.
const oldAssets = await all(`${repo}/releases/${id}/assets`)

await verify(id, 're-targeting')
// Send tag_name too: a draft PATCHed without it loses its tag name.
await gh('PATCH', `${repo}/releases/${id}`, { body: { tag_name: tag, target_commitish: SHA } })

for (const asset of oldAssets) {
  await verify(id, `removing ${asset.name}`)
  await gh('DELETE', `${repo}/releases/assets/${asset.id}`, { ok: [204, 404] })
}

for (const p of files) {
  // GitHub turns spaces into dots in asset names; do it here so names are predictable.
  const name = basename(p).replace(/ /g, '.')
  const body = await readFile(p)
  const { upload_url } = await verify(id, `uploading ${name}`)
  const uploadBase = upload_url.replace(/\{.*\}$/, '')
  await gh('POST', `${uploadBase}?name=${encodeURIComponent(name)}`, {
    ok: [201],
    raw: body,
    contentType: 'application/octet-stream',
  })
  console.log(`uploaded ${name}`)
}
await verify(id, 'finishing')
console.log(`${tag}: ${files.length} files attached to draft ${id}`)
