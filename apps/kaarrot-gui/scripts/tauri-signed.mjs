#!/usr/bin/env node

import { spawnSync } from 'node:child_process'
import console from 'node:console'
import { dirname, join, resolve } from 'node:path'
import process from 'node:process'
import { fileURLToPath } from 'node:url'
import { signingSetup } from './sign-windows.mjs'

const SCRIPTS_DIR = dirname(fileURLToPath(import.meta.url))
const GUI_DIR = resolve(SCRIPTS_DIR, '..')

try {
  const setup = signingSetup()
  console.log(`[sign] certificate ${setup.thumbprint}, signtool ${setup.signtool}`)
} catch (e) {
  console.error(`\n[sign] ERROR: ${e instanceof Error ? e.message : String(e)}\n`)
  process.exit(1)
}

const signCommand = { cmd: process.execPath, args: [join(SCRIPTS_DIR, 'sign-windows.mjs'), '%1'] }
const args = [
  join(GUI_DIR, 'node_modules', '@tauri-apps', 'cli', 'tauri.js'),
  'build',
  '--config',
  join('src-tauri', 'tauri.release.conf.json'),
  '--config',
  JSON.stringify({ bundle: { windows: { signCommand } } }),
  ...process.argv.slice(2),
]
const result = spawnSync(process.execPath, args, { cwd: GUI_DIR, stdio: 'inherit' })
if (result.error) console.error(`[sign] ERROR: could not run the build: ${result.error}`)
process.exit(result.status ?? 1)
