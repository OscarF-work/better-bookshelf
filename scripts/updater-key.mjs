// Check the updater signing key from the TAURI_SIGNING_PRIVATE_KEY secret and
// hand it to `tauri build` as a file. Run by the release workflow's desktop
// jobs before the build.
//
// A key pasted into the GitHub secrets page easily picks up stray spaces or
// line breaks, or loses the trailing "=" padding when it is selected by
// double-clicking. Those don't change the key itself, so they are cleaned up
// here; anything else stops the build with a message that says what to fix,
// instead of Tauri's "failed to decode secret key".
//
// The cleaned key is written to $RUNNER_TEMP/updater.key (owner-only), and
// TAURI_SIGNING_PRIVATE_KEY is set to that path for the later steps; Tauri
// accepts a path there. The workflow deletes the file after the build.

import { appendFileSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'

function fail(msg) {
  console.error(`::error::${msg}`)
  process.exit(1)
}

const raw = process.env.UPDATER_KEY ?? ''
const { RUNNER_TEMP, GITHUB_ENV } = process.env
if (!RUNNER_TEMP || !GITHUB_ENV) fail('run this inside GitHub Actions')
if (!raw.trim()) fail('Add the TAURI_SIGNING_PRIVATE_KEY repository secret (see README, Releases).')

/** Strict base64: only the alphabet, padding restored if it was cut off. */
function decodeBase64(s, what) {
  let t = s.replace(/\s+/g, '').replace(/=+$/, '')
  if (!/^[A-Za-z0-9+/]+$/.test(t) || t.length % 4 === 1) return null
  t += '='.repeat((4 - (t.length % 4)) % 4)
  return { text: t, bytes: Buffer.from(t, 'base64'), what }
}

const help =
  'Copy the whole contents of updater.key again (it is one line of about 350 characters ending in "=="), ' +
  'paste it into the TAURI_SIGNING_PRIVATE_KEY secret and run the workflow again.'

// Allow the secret to be pasted with surrounding quotes.
const outer = decodeBase64(raw.trim().replace(/^["']|["']$/g, ''), 'secret')
if (!outer) fail(`TAURI_SIGNING_PRIVATE_KEY isn't valid base64. ${help}`)

// Inside is a minisign secret key file: a comment line, then the key.
const lines = outer.bytes.toString('utf8').split(/\r?\n/)
if (!lines[0]?.startsWith('untrusted comment:') || !lines[1]) {
  fail(`TAURI_SIGNING_PRIVATE_KEY isn't a Tauri updater private key, or part of it is missing. ${help}`)
}
const inner = decodeBase64(lines[1], 'key')
// sig alg (2) + kdf alg (2) + checksum alg (2) + salt (32) + limits (16) + keynum, key, checksum (104)
if (!inner || inner.bytes.length !== 158 || inner.bytes.subarray(0, 2).toString() !== 'Ed') {
  fail(`TAURI_SIGNING_PRIVATE_KEY is cut short or changed. ${help}`)
}

const cleaned = Buffer.from(`${lines[0]}\n${inner.text}\n`).toString('base64')
if (cleaned !== raw) console.log('Cleaned up whitespace or padding in TAURI_SIGNING_PRIVATE_KEY.')

const path = join(RUNNER_TEMP, 'updater.key')
writeFileSync(path, cleaned, { mode: 0o600 })
appendFileSync(GITHUB_ENV, `TAURI_SIGNING_PRIVATE_KEY=${path}\n`)
console.log('Updater signing key looks right.')
