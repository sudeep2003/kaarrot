#!/usr/bin/env node

import { Buffer } from 'node:buffer'
import { spawnSync } from 'node:child_process'
import console from 'node:console'
import { existsSync, mkdirSync, renameSync, rmSync, writeFileSync } from 'node:fs'
import { dirname, join, resolve } from 'node:path'
import process from 'node:process'
import { fileURLToPath } from 'node:url'

const URL = 'https://aka.ms/vs/17/release/vc_redist.x64.exe'
const GUI_DIR = resolve(dirname(fileURLToPath(import.meta.url)), '..')
const TARGET = join(GUI_DIR, 'src-tauri', 'windows', 'redist', 'vc_redist.x64.exe')
const LABEL = '[vc-redist]'

function fail(message) {
  console.error(`\n${LABEL} ERROR: ${message}\n`)
  process.exit(1)
}

function info(message) {
  console.log(`${LABEL} ${message}`)
}

function signedByMicrosoft(file) {
  const root = process.env.SystemRoot || 'C:\\Windows'
  const powershell = join(root, 'System32', 'WindowsPowerShell', 'v1.0', 'powershell.exe')
  const script =
    '$s = Get-AuthenticodeSignature -LiteralPath $env:KAARROT_REDIST; ' +
    "if ($s.Status -eq 'Valid' -and $s.SignerCertificate.Subject -match 'O=Microsoft Corporation') " +
    "{ 'valid' } else { 'invalid: ' + $s.Status + ' ' + $s.SignerCertificate.Subject }"
  const result = spawnSync(powershell, ['-NoProfile', '-NonInteractive', '-Command', script], {
    env: {
      ...Object.fromEntries(
        Object.entries(process.env).filter(([k]) => k.toLowerCase() !== 'psmodulepath'),
      ),
      KAARROT_REDIST: file,
    },
    encoding: 'utf8',
  })
  if (result.status !== 0) {
    fail(`could not check the signature of ${file}: ${result.stderr || result.error}`)
  }
  const verdict = result.stdout.trim()
  if (verdict !== 'valid') info(`signature check: ${verdict} ${result.stderr.trim()}`)
  return verdict === 'valid'
}

async function main() {
  if (process.platform !== 'win32') fail('the Windows installer can only be built on Windows')

  if (existsSync(TARGET) && signedByMicrosoft(TARGET)) {
    info(`already present and signed by Microsoft: ${TARGET}`)
    return
  }

  info(`downloading ${URL}`)
  const response = await globalThis.fetch(URL, { redirect: 'follow' })
  if (!response.ok) fail(`download failed: HTTP ${response.status} from ${response.url}`)
  const bytes = Buffer.from(await response.arrayBuffer())

  mkdirSync(dirname(TARGET), { recursive: true })
  const partial = `${TARGET}.download`
  writeFileSync(partial, bytes)
  if (!signedByMicrosoft(partial)) {
    rmSync(partial, { force: true })
    fail('the downloaded file does not carry a valid Microsoft signature — not bundled')
  }
  renameSync(partial, TARGET)
  info(`saved ${bytes.length} bytes, signed by Microsoft: ${TARGET}`)
}

main().catch((e) => fail(String(e)))
