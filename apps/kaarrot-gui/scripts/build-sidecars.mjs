#!/usr/bin/env node

import { spawnSync } from 'node:child_process'
import console from 'node:console'
import { copyFileSync, existsSync, mkdirSync, readFileSync, statSync } from 'node:fs'
import { basename, dirname, join, resolve } from 'node:path'
import process from 'node:process'
import { fileURLToPath } from 'node:url'

const GUI_DIR = resolve(dirname(fileURLToPath(import.meta.url)), '..')
const TAURI_DIR = join(GUI_DIR, 'src-tauri')
const TAURI_CONF = join(TAURI_DIR, 'tauri.conf.json')
const GUI_MANIFEST = join(TAURI_DIR, 'Cargo.toml')

const LABEL = '[sidecars]'

function fail(message) {
  console.error(`\n${LABEL} ERROR: ${message}\n`)
  process.exit(1)
}

function info(message) {
  console.log(`${LABEL} ${message}`)
}

function run(command, args, { cwd, capture = false } = {}) {
  const result = spawnSync(command, args, {
    cwd,
    stdio: ['ignore', capture ? 'pipe' : 'inherit', 'inherit'],
    encoding: 'utf8',
    maxBuffer: 64 * 1024 * 1024,
  })
  if (result.error) {
    fail(
      `could not run \`${command}\`: ${result.error.message}\n` +
        `  Is it installed and on PATH? (needed: cargo and rustc from the Rust toolchain)`,
    )
  }
  if (result.status !== 0) {
    fail(`\`${command} ${args.join(' ')}\` exited with status ${result.status}`)
  }
  return result.stdout ?? ''
}

function hostTriple() {
  const line = run('rustc', ['-vV'], { capture: true })
    .split(/\r?\n/)
    .find((l) => l.startsWith('host: '))
  if (!line) {
    fail('`rustc -vV` printed no `host:` line, so the target triple cannot be derived')
  }
  return line.slice('host: '.length).trim()
}

function resolveTriple(argv, host) {
  const joined = argv.find((a) => a.startsWith('--target='))
  if (joined) {
    const value = joined.slice('--target='.length)
    if (!value) fail('`--target=` was given without a triple')
    return { triple: value, source: '--target' }
  }
  const flag = argv.indexOf('--target')
  if (flag !== -1) {
    const value = argv[flag + 1]
    if (!value || value.startsWith('-')) {
      fail('`--target` was given without a triple')
    }
    return { triple: value, source: '--target' }
  }
  const fromEnv = process.env.TAURI_ENV_TARGET_TRIPLE
  if (fromEnv) return { triple: fromEnv.trim(), source: 'TAURI_ENV_TARGET_TRIPLE' }
  return { triple: host, source: '`rustc -vV` host' }
}

function resolveProfile(argv) {
  const wantsDebug = argv.includes('--debug')
  const wantsRelease = argv.includes('--release')
  if (wantsDebug && wantsRelease) {
    fail('`--debug` and `--release` are mutually exclusive')
  }
  if (wantsDebug) return { debug: true, source: '--debug' }
  if (wantsRelease) return { debug: false, source: '--release' }
  if (process.env.TAURI_ENV_DEBUG === 'true') {
    return { debug: true, source: 'TAURI_ENV_DEBUG' }
  }
  return { debug: false, source: 'default' }
}

function sidecarsFromConfig() {
  if (!existsSync(TAURI_CONF)) {
    fail(`expected the Tauri config at ${TAURI_CONF}, but it is not there`)
  }
  let config
  try {
    config = JSON.parse(readFileSync(TAURI_CONF, 'utf8'))
  } catch (e) {
    fail(`could not parse ${TAURI_CONF}: ${e.message}`)
  }
  const entries = config.bundle?.externalBin
  if (!Array.isArray(entries) || entries.length === 0) {
    fail(
      `${TAURI_CONF} declares no \`bundle.externalBin\`.\n` +
        `  Without it the installer ships kaarrot-gui.exe alone: kaarrotd is never\n` +
        `  installed, connect_or_spawn fails, and the app window never opens.\n` +
        `  Restore the externalBin entries rather than removing this build step.`,
    )
  }
  return entries.map((entry) => {
    if (typeof entry !== 'string' || entry.length === 0) {
      fail(`\`bundle.externalBin\` contains a non-string entry: ${JSON.stringify(entry)}`)
    }
    const name = basename(entry)
    if (!name) fail(`\`bundle.externalBin\` entry "${entry}" has no file name`)
    return { name, stageBase: resolve(TAURI_DIR, entry) }
  })
}

function workspaceRoot() {
  if (!existsSync(GUI_MANIFEST)) {
    fail(`expected the GUI crate manifest at ${GUI_MANIFEST}, but it is not there`)
  }
  const manifest = run(
    'cargo',
    ['locate-project', '--workspace', '--message-format', 'plain', '--manifest-path', GUI_MANIFEST],
    { capture: true },
  ).trim()
  if (!manifest) {
    fail('`cargo locate-project --workspace` returned nothing; is this still a cargo workspace?')
  }
  return dirname(manifest)
}

function buildSidecars({ root, triple, host, debug, names }) {
  const args = ['build', '--message-format', 'json-render-diagnostics']
  if (!debug) args.push('--release')
  if (triple !== host) args.push('--target', triple)
  for (const name of names) args.push('-p', name)

  info(`cargo ${args.join(' ')}`)
  const stdout = run('cargo', args, { cwd: root, capture: true })

  const found = new Map()
  for (const line of stdout.split(/\r?\n/)) {
    if (!line.startsWith('{')) continue
    let msg
    try {
      msg = JSON.parse(line)
    } catch {
      continue
    }
    if (msg.reason !== 'compiler-artifact' || !msg.executable) continue
    if (!Array.isArray(msg.target?.kind) || !msg.target.kind.includes('bin')) continue
    if (!names.includes(msg.target.name)) continue
    found.set(msg.target.name, msg.executable)
  }
  return found
}

function main() {
  const argv = process.argv.slice(2)
  const host = hostTriple()
  const { triple, source: tripleSource } = resolveTriple(argv, host)
  const { debug, source: profileSource } = resolveProfile(argv)
  const exeSuffix = triple.includes('windows') ? '.exe' : ''

  info(`target triple: ${triple} (from ${tripleSource}; host is ${host})`)
  info(`profile: ${debug ? 'debug' : 'release'} (from ${profileSource})`)

  const sidecars = sidecarsFromConfig()
  const names = sidecars.map((s) => s.name)
  info(`externalBin declares ${names.length} sidecar(s): ${names.join(', ')}`)

  const root = workspaceRoot()
  info(`workspace root: ${root}`)

  const built = buildSidecars({ root, triple, host, debug, names })

  const missing = names.filter((name) => !built.has(name))
  if (missing.length > 0) {
    fail(
      `cargo reported no executable for: ${missing.join(', ')}.\n` +
        `  Each \`bundle.externalBin\` entry must name a workspace member that produces\n` +
        `  a [[bin]] of the same name. Shipping without one yields an installer whose\n` +
        `  app cannot start.`,
    )
  }

  const staged = []
  for (const { name, stageBase } of sidecars) {
    const from = built.get(name)
    if (!existsSync(from)) {
      fail(`cargo reported \`${name}\` at ${from}, but nothing is there`)
    }
    const to = `${stageBase}-${triple}${exeSuffix}`
    mkdirSync(dirname(to), { recursive: true })
    try {
      copyFileSync(from, to)
    } catch (e) {
      fail(`could not copy ${from} -> ${to}: ${e.message}`)
    }
    let size = 0
    try {
      size = statSync(to).size
    } catch (e) {
      fail(`staged ${to} but could not stat it: ${e.message}`)
    }
    if (size === 0) {
      fail(`staged ${to} is empty — refusing to bundle a zero-byte sidecar`)
    }
    staged.push({ to, size })
  }

  info(`staged ${staged.length} sidecar(s):`)
  for (const { to, size } of staged) {
    info(`  ${to}  (${(size / 1024 / 1024).toFixed(2)} MiB)`)
  }
  info(`Tauri strips the -${triple} suffix when it installs them beside the main binary.`)
}

main()
