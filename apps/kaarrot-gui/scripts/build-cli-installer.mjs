#!/usr/bin/env node

import { spawnSync } from 'node:child_process'
import console from 'node:console'
import { existsSync, readFileSync } from 'node:fs'
import { dirname, join, resolve } from 'node:path'
import process from 'node:process'
import { fileURLToPath } from 'node:url'

const GUI = resolve(dirname(fileURLToPath(import.meta.url)), '..')
const ROOT = resolve(GUI, '..', '..')
const WINDOWS = join(GUI, 'src-tauri', 'windows')
const NSIS = join(process.env.LOCALAPPDATA ?? '', 'tauri', 'NSIS')
const { version } = JSON.parse(readFileSync(join(GUI, 'src-tauri', 'tauri.conf.json'), 'utf8'))
const out = join(ROOT, 'target', 'release', 'bundle', 'nsis', `Kaarrot-CLI_${version}_x64-setup.exe`)

const defines = {
  VERSION: version,
  BINDIR: join(ROOT, 'target', 'release'),
  REDIST: join(WINDOWS, 'redist', 'vc_redist.x64.exe'),
  LICENSEFILE: join(ROOT, 'LICENSE'),
  PLUGINS: join(NSIS, 'Plugins', 'x86-unicode', 'additional'),
  OUTFILE: out,
}
const needed = [join(NSIS, 'makensis.exe'), defines.REDIST, defines.LICENSEFILE, defines.PLUGINS,
  ...['kaarrot', 'kaarrotd', 'kaarrot-helper', 'kaarrot-pool'].map((n) => join(defines.BINDIR, `${n}.exe`))]
const missing = needed.filter((p) => !existsSync(p))
if (missing.length) {
  console.error(`[cli-installer] run \`npm run tauri:release\` first; missing:\n  ${missing.join('\n  ')}`)
  process.exit(1)
}

const args = ['-V2', '-INPUTCHARSET', 'UTF8', ...Object.entries(defines).map(([k, v]) => `-D${k}=${v}`), 'cli.nsi']
const run = spawnSync(join(NSIS, 'makensis.exe'), args, { cwd: WINDOWS, stdio: 'inherit' })
if (run.status !== 0) process.exit(run.status ?? 1)
console.log(`[cli-installer] ${out}`)
