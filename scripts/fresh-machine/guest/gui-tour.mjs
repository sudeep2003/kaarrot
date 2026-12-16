import { mkdirSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import process from 'node:process'

const [, , outDir, portArg, ...flags] = process.argv
if (!outDir) {
  console.error('usage: node gui-tour.mjs <outDir> [port] [--trust-ca]')
  process.exit(2)
}
const port = Number(portArg || 9222)
const trustCa = flags.includes('--trust-ca')
mkdirSync(outDir, { recursive: true })

const SCREENS = [
  ['overview', 'Overview'],
  ['services', 'Services'],
  ['projects', 'Projects'],
  ['php', 'PHP'],
  ['node', 'Node.js'],
  ['database', 'Database'],
  ['ssl', 'SSL'],
  ['mail', 'Mail'],
  ['watcher', 'Watcher'],
  ['debug', 'Debug'],
  ['tooling', 'Tooling'],
  ['logs', 'Logs'],
  ['doctor', 'Doctor'],
  ['settings', 'Settings'],
]

const RELOAD_NOISE = /Couldn't find callback id .* app is reloaded/

const sleep = (ms) => new Promise((r) => setTimeout(r, ms))

const targets = await (await fetch(`http://127.0.0.1:${port}/json`)).json()
const page = targets.find((t) => t.type === 'page')
if (!page) {
  console.error('no page target on the DevTools port')
  process.exit(2)
}

const ws = new WebSocket(page.webSocketDebuggerUrl)
await new Promise((resolve, reject) => {
  ws.onopen = resolve
  ws.onerror = reject
})

let nextId = 0
const pending = new Map()
const events = []
let currentScreen = 'startup'

ws.onmessage = (msg) => {
  const m = JSON.parse(msg.data)
  if (m.id && pending.has(m.id)) {
    pending.get(m.id)(m)
    pending.delete(m.id)
    return
  }
  const p = m.params || {}
  switch (m.method) {
    case 'Runtime.exceptionThrown': {
      const d = p.exceptionDetails || {}
      events.push({ kind: 'exception', screen: currentScreen, text: d.exception?.description || d.text || 'exception', url: d.url || '' })
      break
    }
    case 'Runtime.consoleAPICalled':
      if (p.type === 'error' || p.type === 'assert' || p.type === 'warning') {
        const text = (p.args || []).map((a) => a.value ?? a.description ?? '').join(' ').slice(0, 500)
        if (RELOAD_NOISE.test(text)) break
        events.push({ kind: 'console', level: p.type === 'warning' ? 'warning' : 'error', screen: currentScreen, text })
      }
      break
    case 'Log.entryAdded':
      if (p.entry?.level === 'error') {
        events.push({ kind: 'console', level: 'error', screen: currentScreen, text: `${p.entry.source}: ${p.entry.text}`.slice(0, 500), url: p.entry.url || '' })
      }
      break
    case 'Network.loadingFailed':
      if (!p.canceled) events.push({ kind: 'network', screen: currentScreen, text: p.errorText, requestId: p.requestId })
      break
    case 'Network.responseReceived':
      if (p.response?.status >= 400) events.push({ kind: 'network', screen: currentScreen, text: `HTTP ${p.response.status}`, url: p.response.url })
      break
  }
}

const send = (method, params = {}) =>
  new Promise((resolve) => {
    const id = ++nextId
    pending.set(id, resolve)
    ws.send(JSON.stringify({ id, method, params }))
  })

const evaluate = async (expression) => {
  const r = await send('Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true })
  if (r.result?.exceptionDetails) throw new Error(r.result.exceptionDetails.exception?.description || 'evaluate failed')
  return r.result?.result?.value
}

const shot = async (file) => {
  const r = await send('Page.captureScreenshot', { format: 'png' })
  if (!r.result?.data) return null
  writeFileSync(join(outDir, file), Buffer.from(r.result.data, 'base64'))
  return file
}

const click = async (x, y) => {
  await send('Input.dispatchMouseEvent', { type: 'mouseMoved', x, y })
  await send('Input.dispatchMouseEvent', { type: 'mousePressed', x, y, button: 'left', clickCount: 1 })
  await send('Input.dispatchMouseEvent', { type: 'mouseReleased', x, y, button: 'left', clickCount: 1 })
}

const centreOf = (finder) =>
  evaluate(`(() => { const el = (${finder})(); if (!el) return null;
    el.scrollIntoView({ block: 'center' }); const r = el.getBoundingClientRect();
    return { x: r.x + r.width / 2, y: r.y + r.height / 2 } })()`)

const key = async (k, code, vk, modifiers = 0) => {
  await send('Input.dispatchKeyEvent', { type: 'keyDown', key: k, code, windowsVirtualKeyCode: vk, modifiers })
  await send('Input.dispatchKeyEvent', { type: 'keyUp', key: k, code, windowsVirtualKeyCode: vk, modifiers })
}

const settle = async (timeoutMs = 8000) => {
  const end = Date.now() + timeoutMs
  await sleep(600)
  while (Date.now() < end) {
    const busy = await evaluate(`!!document.querySelector('main [aria-busy="true"]')`)
    if (!busy) return true
    await sleep(300)
  }
  return false
}

const trustButtonState = `(() => { const b = [...document.querySelectorAll('main button')].map(b => b.innerText.trim());
  return b.includes('Trusted') ? 'trusted' : b.includes('Trust') ? 'trust' : b.includes('Trusting…') ? 'busy' : 'none' })()`
const pressTrust = async () => {
  const out = { clicked: false, trusted: false, ms: 0, note: '' }
  const t = Date.now()
  const before = await evaluate(trustButtonState)
  if (before === 'trusted') return { ...out, trusted: true, note: 'already trusted' }
  const btn = await centreOf(`() => [...document.querySelectorAll('main button')].find(b => b.innerText.trim() === 'Trust')`)
  if (!btn) return { ...out, note: 'no Trust button on the SSL screen' }
  await click(btn.x, btn.y)
  out.clicked = true
  for (let i = 0; i < 90 && !out.trusted; i++) {
    await sleep(500)
    out.trusted = (await evaluate(trustButtonState)) === 'trusted'
  }
  out.ms = Date.now() - t
  if (!out.trusted) {
    const toasts = await evaluate(`[...document.querySelectorAll('[data-sonner-toast]')].map(t => t.innerText.replace(/\\s+/g, ' ')).join(' / ')`)
    out.note = toasts || 'the button never changed to Trusted within 45 s'
  }
  return out
}

await send('Runtime.enable')
await send('Log.enable')
await send('Network.enable')
await send('Page.enable')

const t0 = Date.now()
await send('Page.reload', { ignoreCache: true })
let rendered = false
for (let i = 0; i < 60 && !rendered; i++) {
  await sleep(500)
  try {
    rendered = await evaluate(`!!document.querySelector('nav button')`)
  } catch {
    rendered = false
  }
}
const result = {
  url: page.url,
  renderedAfterReloadMs: rendered ? Date.now() - t0 : null,
  firstRun: { shown: false, dismissed: false, shot: null },
  screens: [],
  palette: null,
  exceptions: [],
  console: [],
  network: [],
}
result.launchShot = await shot('00-launch.png')

if (!rendered) {
  result.screens.push({ id: 'shell', label: 'App shell', ok: false, problem: 'the sidebar never rendered', shot: result.launchShot })
} else {
  currentScreen = 'first-run'
  const wizard = await evaluate(`[...document.querySelectorAll('[role=dialog]')].some(d => /Skip setup/i.test(d.innerText))`)
  if (wizard) {
    result.firstRun.shown = true
    result.firstRun.shot = await shot('01-first-run.png')
    const skip = await centreOf(`() => [...document.querySelectorAll('[role=dialog] button')].find(b => /Skip setup/i.test(b.innerText))`)
    if (skip) {
      await click(skip.x, skip.y)
      await sleep(800)
      result.firstRun.dismissed = !(await evaluate(`[...document.querySelectorAll('[role=dialog]')].some(d => /Skip setup/i.test(d.innerText))`))
    }
  }

  let n = 2
  for (const [id, label] of SCREENS) {
    currentScreen = id
    const before = events.length
    const entry = { id, label, ok: true, problem: '', shot: null, ms: 0, textLength: 0, settled: true }
    const btn = await centreOf(`() => [...document.querySelectorAll('nav button')].find(b => {
      const s = b.querySelector('span'); return (s ? s.innerText : b.innerText).trim() === ${JSON.stringify(label)} })`)
    if (!btn) {
      entry.ok = false
      entry.problem = 'no sidebar entry'
      result.screens.push(entry)
      continue
    }
    const start = Date.now()
    await click(btn.x, btn.y)
    entry.settled = await settle()
    entry.ms = Date.now() - start
    const state = await evaluate(`(() => { const main = document.querySelector('main');
      const alert = main && [...main.querySelectorAll('[role=alert]')].find(a => a.closest('[data-sonner-toast]') === null && a.innerText.trim());
      return { hasMain: !!main, text: main ? main.innerText.trim().length : 0,
        boundary: alert ? alert.innerText.trim().slice(0, 300) : '' } })()`)
    entry.textLength = state.text
    if (!state.hasMain) { entry.ok = false; entry.problem = 'no <main> element' }
    else if (state.boundary) { entry.ok = false; entry.problem = `error shown: ${state.boundary}` }
    else if (state.text < 15) { entry.ok = false; entry.problem = 'screen is empty' }
    if (!entry.settled && entry.ok) entry.problem = 'still loading after 8 s'
    if (events.slice(before).some((e) => e.kind === 'exception')) {
      entry.ok = false
      entry.problem = entry.problem || 'uncaught exception while open'
    }
    if (id === 'ssl' && trustCa) result.trustCa = await pressTrust()
    entry.shot = await shot(`${String(n++).padStart(2, '0')}-${id}.png`)
    result.screens.push(entry)
  }

  currentScreen = 'palette'
  await key('k', 'KeyK', 75, 2)
  await sleep(600)
  const open = await evaluate(`!!document.querySelector('[cmdk-root], [cmdk-input]')`)
  result.palette = { opens: open, shot: await shot(`${String(n++).padStart(2, '0')}-palette.png`) }
  await key('Escape', 'Escape', 27)
  if (!open) result.screens.push({ id: 'palette', label: 'Command palette (Ctrl+K)', ok: false, problem: 'did not open', shot: result.palette.shot })
}

result.exceptions = events.filter((e) => e.kind === 'exception')
result.console = events.filter((e) => e.kind === 'console')
result.network = events.filter((e) => e.kind === 'network')
writeFileSync(join(outDir, 'gui.json'), JSON.stringify(result, null, 2))
console.log(
  `${result.screens.length} screens, ${result.screens.filter((s) => !s.ok).length} with problems; ` +
    `${result.exceptions.length} exceptions, ${result.console.length} console, ${result.network.length} network`,
)
ws.close()
