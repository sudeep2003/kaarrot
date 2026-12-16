#!/usr/bin/env node

import { spawnSync } from 'node:child_process'
import console from 'node:console'
import { existsSync, readdirSync } from 'node:fs'
import { join, resolve } from 'node:path'
import process from 'node:process'
import { fileURLToPath } from 'node:url'

const LABEL = '[sign]'

export class SigningSetupError extends Error {}

function newestSdkSigntool() {
  const kits = join(process.env['ProgramFiles(x86)'] || 'C:\\Program Files (x86)', 'Windows Kits', '10', 'bin')
  if (!existsSync(kits)) return null
  const versions = readdirSync(kits)
    .filter((name) => /^\d+(\.\d+)+$/.test(name))
    .filter((name) => existsSync(join(kits, name, 'x64', 'signtool.exe')))
    .sort((a, b) => {
      const pa = a.split('.').map(Number)
      const pb = b.split('.').map(Number)
      for (let i = 0; i < Math.max(pa.length, pb.length); i++) {
        const d = (pa[i] ?? 0) - (pb[i] ?? 0)
        if (d !== 0) return d
      }
      return 0
    })
  const newest = versions.at(-1)
  return newest ? join(kits, newest, 'x64', 'signtool.exe') : null
}

export function signingSetup(env = process.env) {
  if (process.platform !== 'win32') {
    throw new SigningSetupError('Windows code signing needs signtool, which only runs on Windows')
  }
  const problems = []

  const thumbprint = (env.KAARROT_SIGN_THUMBPRINT || '').replace(/[\s:]/g, '').toUpperCase()
  if (!thumbprint) {
    problems.push('KAARROT_SIGN_THUMBPRINT is not set — the SHA-1 thumbprint of the code-signing certificate')
  } else if (!/^[0-9A-F]{40}$/.test(thumbprint)) {
    problems.push('KAARROT_SIGN_THUMBPRINT is not a SHA-1 thumbprint (40 hexadecimal characters)')
  }

  const timestampUrl = (env.KAARROT_SIGN_TIMESTAMP_URL || '').trim()
  if (!timestampUrl) {
    problems.push("KAARROT_SIGN_TIMESTAMP_URL is not set — the RFC 3161 timestamp server your certificate's issuer gives")
  } else if (!/^https?:\/\/\S+$/.test(timestampUrl)) {
    problems.push('KAARROT_SIGN_TIMESTAMP_URL is not an http(s) URL')
  }

  const signtool = env.KAARROT_SIGNTOOL ? resolve(env.KAARROT_SIGNTOOL) : newestSdkSigntool()
  if (!signtool) {
    problems.push('signtool.exe was not found in the Windows SDK — install the SDK or set KAARROT_SIGNTOOL')
  } else if (!existsSync(signtool)) {
    problems.push(`KAARROT_SIGNTOOL points at ${signtool}, which does not exist`)
  }

  if (problems.length > 0) {
    throw new SigningSetupError(
      `cannot sign the release:\n  - ${problems.join('\n  - ')}`,
    )
  }
  return { signtool, thumbprint, timestampUrl, machineStore: env.KAARROT_SIGN_MACHINE_STORE === '1' }
}

function run(signtool, args) {
  const result = spawnSync(signtool, args, { encoding: 'utf8' })
  return { ok: result.status === 0, output: `${result.stdout || ''}${result.stderr || ''}${result.error || ''}`.trim() }
}

function sign(file, setup) {
  const signArgs = ['sign', '/sha1', setup.thumbprint]
  if (setup.machineStore) signArgs.push('/sm')
  signArgs.push('/fd', 'sha256', '/tr', setup.timestampUrl, '/td', 'sha256', '/d', 'Kaarrot', file)

  const signed = run(setup.signtool, signArgs)
  if (!signed.ok) throw new Error(`signtool could not sign ${file}:\n${signed.output}`)

  const verified = run(setup.signtool, ['verify', '/pa', file])
  if (!verified.ok) throw new Error(`${file} was signed, but its signature does not verify:\n${verified.output}`)
  console.log(`${LABEL} signed and verified ${file}`)
}

function main() {
  const file = process.argv[2]
  if (!file || process.argv.length !== 3) {
    console.error(`${LABEL} usage: node sign-windows.mjs <file>`)
    process.exit(2)
  }
  try {
    const target = resolve(file)
    if (!existsSync(target)) throw new Error(`no such file: ${target}`)
    sign(target, signingSetup())
  } catch (e) {
    console.error(`\n${LABEL} ERROR: ${e instanceof Error ? e.message : String(e)}\n`)
    process.exit(1)
  }
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) main()
