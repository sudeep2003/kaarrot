import { appendFileSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import process from 'node:process'
import { connect, sleep, DIALOG, dialogTitle } from './cdp.mjs'

const [, , outDir, portArg, ...flags] = process.argv
const flag = (n) => flags.find((f) => f.startsWith(`--${n}=`))?.slice(n.length + 3)
const port = Number(portArg || 9222)
const total = Number(flag('actions') || 2000)
const seed = Number(flag('seed') || Date.now() % 1e9)
const CHECK_EVERY = 50

let s = seed >>> 0
const rand = () => {
  s = (s + 0x6d2b79f5) >>> 0
  let t = s
  t = Math.imul(t ^ (t >>> 15), t | 1)
  t ^= t + Math.imul(t ^ (t >>> 7), t | 61)
  return ((t ^ (t >>> 14)) >>> 0) / 4294967296
}
const pick = (a) => a[Math.floor(rand() * a.length)]

const k = await connect(port, outDir)
const { evaluate, click, key, send, shot } = k
await k.closeDialogs()

const SCREENS = ['Overview', 'Services', 'Projects', 'PHP', 'Node.js', 'Database', 'SSL', 'Mail', 'Watcher', 'Debug', 'Tooling', 'Logs', 'Doctor', 'Settings']
const NEVER = /quit|close to tray|^remove$|^delete$|^drop$|clear all|share|browse|minimize|maximize|install components|install php|install node|restart background|turn on xdebug|^open(?! inbox)|phpmyadmin|in browser|terminal|editor|vs ?code|explorer/i
const GARBAGE = ['', ' ', 'a', '../../etc', 'x'.repeat(300), '<script>alert(1)</script>', "'; DROP TABLE x;--", 'ünï©ødé', 'CON', 'my site', '%s%n%x', '\\\\?\\C:\\', '0', '-1', '🚀🚀']

const targets = (selector) =>
  evaluate(`[...document.querySelectorAll(${JSON.stringify(selector)})].filter(el => {
      const r = el.getBoundingClientRect(); const t = (el.innerText || el.title || el.getAttribute('aria-label') || '').trim();
      return r.width > 2 && r.height > 2 && r.bottom > 0 && r.top < innerHeight && !el.disabled && !${NEVER}.test(t) })
    .map(el => { const r = el.getBoundingClientRect(); return { x: r.x + r.width / 2, y: r.y + r.height / 2,
      label: (el.innerText || el.title || el.getAttribute('aria-label') || el.tagName).trim().slice(0, 40) } })`)

const ACTIONS = [
  ['screen', 20, async () => {
    const name = pick(SCREENS)
    const ok = await k.clickWhere(`() => [...document.querySelectorAll('nav button')].find(b => (b.querySelector('span')?.innerText || b.innerText).trim() === ${JSON.stringify(name)})`)
    return `go ${name}${ok ? '' : ' (missing)'}`
  }],
  ['button', 25, async () => {
    const t = await targets('main button, [role=dialog] button')
    if (!t.length) return 'button (none)'
    const b = pick(t)
    await click(b.x, b.y)
    return `click "${b.label}"`
  }],
  ['switch', 10, async () => {
    const t = await targets('main [role=switch], [role=dialog] [role=switch]')
    if (!t.length) return 'switch (none)'
    const b = pick(t)
    await click(b.x, b.y)
    return `toggle "${b.label}"`
  }],
  ['type', 12, async () => {
    const t = await targets('main input:not([type=password]), main textarea, [role=dialog] input, [role=dialog] textarea')
    if (!t.length) return 'type (no input)'
    const b = pick(t)
    const text = pick(GARBAGE)
    await click(b.x, b.y)
    await key('a', 'KeyA', 65, 2)
    if (text) await send('Input.insertText', { text })
    if (rand() < 0.4) await key('Enter', 'Enter', 13)
    return `type ${JSON.stringify(text.slice(0, 30))} into "${b.label}"${''}`
  }],
  ['select', 6, async () => {
    const t = await targets('[role=combobox]')
    if (!t.length) return 'select (none)'
    const b = pick(t)
    await click(b.x, b.y)
    await sleep(250)
    const o = await targets('[role=option]')
    if (o.length) { const c = pick(o); await click(c.x, c.y); return `select "${c.label}" in "${b.label}"` }
    await key('Escape', 'Escape', 27)
    return `open "${b.label}"`
  }],
  ['escape', 8, async () => { await key('Escape', 'Escape', 27); return 'Escape' }],
  ['palette', 4, async () => {
    await key('k', 'KeyK', 75, 2)
    await sleep(200)
    await send('Input.insertText', { text: pick(['doc', 'start', 'theme', 'zzz', 'php', 'new']) })
    const enter = rand() < 0.5
    await key(enter ? 'Enter' : 'Escape', enter ? 'Enter' : 'Escape', enter ? 13 : 27)
    return `palette ${enter ? 'Enter' : 'Escape'}`
  }],
  ['theme', 3, async () => { await key('t', 'KeyT', 84, 2); return 'Ctrl+T' }],
  ['scroll', 5, async () => {
    await send('Input.dispatchMouseEvent', { type: 'mouseWheel', x: 700, y: 400, deltaX: 0, deltaY: rand() < 0.5 ? 600 : -600 })
    return 'scroll'
  }],
  ['doubleclick', 4, async () => {
    const t = await targets('main button')
    if (!t.length) return 'double (none)'
    const b = pick(t)
    await click(b.x, b.y)
    await click(b.x, b.y)
    return `double-click "${b.label}"`
  }],
  ['backdrop', 3, async () => { await click(5, 700); return 'click outside' }],
]
const weightTotal = ACTIONS.reduce((n, a) => n + a[1], 0)
const nextAction = () => {
  let r = rand() * weightTotal
  for (const a of ACTIONS) if ((r -= a[1]) < 0) return a
  return ACTIONS[0]
}

const log = []
const problems = []
let seenEvents = 0
let lostDaemon = 0
let silentDaemon = 0
let blockStarted = Date.now()
const actionLog = join(outDir, 'chaos-actions.log')
writeFileSync(actionLog, `seed ${seed}\n`)
const health = async () => {
  const state = await evaluate(`({ nav: !!document.querySelector('nav button'), noDaemon: /CPU\\s*\\u2014/.test(document.body.innerText),
      boundary: [...document.querySelectorAll('main [role=alert]')].filter(a => !a.closest('[data-sonner-toast]') && /went wrong|crash|error/i.test(a.innerText)).map(a => a.innerText.slice(0, 200)) })`).catch((e) => ({ dead: e.message }))
  const fresh = k.result.events.slice(seenEvents).filter((e) => e.kind === 'exception')
  seenEvents = k.result.events.length
  const issues = []
  if (state.dead) issues.push(`window unreachable: ${state.dead}`)
  else {
    if (!state.nav) issues.push('the sidebar is gone')
    if (state.noDaemon) lostDaemon++
    else lostDaemon = 0
    if (lostDaemon >= 2) issues.push('the window has lost its background service (CPU/RAM show "-")')
    if (state.boundary.length) issues.push(`error screen: ${state.boundary[0]}`)
  }
  for (const e of fresh) issues.push(`uncaught: ${e.text.slice(0, 200)}`)
  const probe = await evaluate(`(async () => { const b = window.__TAURI_INTERNALS__; if (!b) return { r: 'no bridge' }; const t0 = Date.now();
      const r = await Promise.race([b.invoke('get_status').then(() => 'ok', (e) => 'error: ' + String(e).slice(0, 160)), new Promise((res) => setTimeout(() => res('timeout'), 10000))]);
      return { r, ms: Date.now() - t0 } })()`).catch((e) => ({ r: `probe failed: ${e.message}` }))
  if (probe.r === 'timeout' || String(probe.r).startsWith('error')) silentDaemon++
  else silentDaemon = 0
  if (silentDaemon >= 2) issues.push(`background service not answering: get_status -> ${probe.r} (twice in a row)`)
  return issues
}

const stuck = []
const unstick = async (i) => {
  await k.closeDialogs().catch(() => {})
  const title = await evaluate(`(${DIALOG}) ? (${dialogTitle}) || 'untitled dialog' : null`).catch(() => null)
  if (!title) return
  stuck.push({ at: i, title, shot: await shot(`chaos-stuck-${i}`).catch(() => null), lastActions: log.slice(-15) })
  console.log(`[${i}] dialog "${title}" would not close; reloading`)
  await send('Page.reload', {})
  await k.until(`!!document.querySelector('nav button')`, 30000)
  seenEvents = k.result.events.length
}

const started = Date.now()
for (let i = 1; i <= total; i++) {
  const [name] = ACTIONS[0]
  const action = nextAction()
  let what
  try {
    what = await action[2]()
  } catch (e) {
    what = `${action[0]} threw: ${e.message.slice(0, 120)}`
  }
  log.push(`${i}: ${what}`)
  appendFileSync(actionLog, `${new Date().toISOString()} ${i}: ${what}\n`)
  await sleep(60 + Math.floor(rand() * 200))
  if (i % CHECK_EVERY === 0 || i === total) {
    const issues = await health()
    const blockSeconds = Math.round((Date.now() - blockStarted) / 1000)
    blockStarted = Date.now()
    const slow = blockSeconds > 300
    if (slow) issues.push(`window unresponsive: the last ${CHECK_EVERY} actions took ${blockSeconds} s`)
    if (issues.length) {
      const file = await shot(`chaos-${i}`).catch(() => null)
      problems.push({ at: i, issues, lastActions: log.slice(-30), shot: file })
      console.log(`[${i}] PROBLEM ${issues.join(' | ')}`)
      if (issues.some((x) => x.startsWith('window unreachable') || x.startsWith('window unresponsive') || x.startsWith('background service not answering'))) break
      await send('Page.reload', {})
      await k.until(`!!document.querySelector('nav button')`, 30000)
      seenEvents = k.result.events.length
    } else {
      if (i % 500 === 0) console.log(`[${i}] ok`)
      if (i % 200 === 0) await unstick(i)
    }
    writeFileSync(join(outDir, 'gui-chaos.json'), JSON.stringify({ seed, actions: i, seconds: Math.round((Date.now() - started) / 1000), problems, stuck, tail: log.slice(-100) }, null, 2))
  }
  void name
}
const consoleErrors = k.result.events.filter((e) => e.kind === 'console').length
writeFileSync(join(outDir, 'gui-chaos.json'), JSON.stringify({ seed, actions: log.length, seconds: Math.round((Date.now() - started) / 1000), problems, stuck, consoleErrors, tail: log.slice(-100) }, null, 2))
console.log(`chaos done: ${log.length} actions, ${problems.length} problems, seed ${seed}`)
k.close()
process.exit(0)
