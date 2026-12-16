#!/usr/bin/env node

import { createHash } from 'node:crypto'
import { readFile } from 'node:fs/promises'
import process from 'node:process'

const args = process.argv.slice(2)
const verify = args.includes('--verify')
const file = args.find((a) => !a.startsWith('--')) ?? 'apps/registry/public/binaries.json'

const TIMEOUT_MS = verify ? 15 * 60_000 : 30_000

async function check({ url, sha256 }) {
  const headers = { 'user-agent': 'curl/8', ...(verify ? {} : { range: 'bytes=0-0' }) }
  const res = await fetch(url, { headers, redirect: 'follow', signal: AbortSignal.timeout(TIMEOUT_MS) })
  if (!res.ok) return `HTTP ${res.status}`
  if ((res.headers.get('content-type') ?? '').startsWith('text/html')) return 'got a web page, not a file'
  if (!verify) {
    await res.body?.cancel()
    return null
  }
  const hash = createHash('sha256')
  for await (const chunk of res.body) hash.update(chunk)
  const got = hash.digest('hex')
  return got === String(sha256).toLowerCase() ? null : `SHA-256 is ${got}, list says ${sha256}`
}

async function checkWithRetry(entry) {
  let reason
  for (let attempt = 0; attempt < 2; attempt++) {
    try {
      reason = await check(entry)
    } catch (e) {
      reason = e instanceof Error ? (e.cause?.code ?? e.message) : String(e)
    }
    if (reason === null) return null
  }
  return reason
}

const { binaries } = JSON.parse(await readFile(file, 'utf8'))
if (!Array.isArray(binaries) || binaries.length === 0) {
  console.error(`no binaries found in ${file}`)
  process.exit(1)
}

const results = await Promise.all(
  binaries.map(async (b) => ({ ...b, reason: await checkWithRetry(b) })),
)
for (const { name, version, url, reason } of results) {
  console.log(reason === null ? `ok    ${name} ${version}` : `FAIL  ${name} ${version} — ${reason}\n      ${url}`)
}
const failed = results.filter((r) => r.reason !== null)
console.log(`\n${results.length - failed.length} of ${results.length} links ok`)
process.exit(failed.length === 0 ? 0 : 1)
