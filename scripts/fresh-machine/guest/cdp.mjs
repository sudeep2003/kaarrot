import { mkdirSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'

export const sleep = (ms) => new Promise((r) => setTimeout(r, ms))

const RELOAD_NOISE = /Couldn't find callback id .* app is reloaded/

export class Skip extends Error {}
export class Warn extends Error {}

export const DIALOG = `[...document.querySelectorAll('[role=dialog],[role=alertdialog]')].pop()`
export const dialogTitle = `(() => { const d = ${DIALOG}; const h = d && d.querySelector('h2, [id*=title]'); return h ? h.innerText.trim() : null })()`
export const MAIN = `document.querySelector('main')`
export const buttonByText = (scope, test) =>
  `() => [...(${scope}).querySelectorAll('button')].find(b => !b.disabled && (${test})(b.innerText.trim()))`
export const bySelector = (scope, selector) => `() => (${scope}).querySelector(${JSON.stringify(selector)})`

export async function connect(port, outDir) {
  mkdirSync(outDir, { recursive: true })
  const targets = await (await fetch(`http://127.0.0.1:${port}/json`)).json()
  const page = targets.find((t) => t.type === 'page')
  if (!page) throw new Error('no page target on the DevTools port')
  const ws = new WebSocket(page.webSocketDebuggerUrl)
  await new Promise((resolve, reject) => {
    ws.onopen = resolve
    ws.onerror = reject
  })

  let nextId = 0
  const pending = new Map()
  const events = []
  const state = { current: 'startup' }
  ws.onmessage = (msg) => {
    const m = JSON.parse(msg.data)
    if (m.id && pending.has(m.id)) {
      pending.get(m.id)(m)
      pending.delete(m.id)
      return
    }
    const p = m.params || {}
    if (m.method === 'Runtime.exceptionThrown') {
      const d = p.exceptionDetails || {}
      events.push({ kind: 'exception', step: state.current, text: d.exception?.description || d.text || 'exception' })
    } else if (m.method === 'Runtime.consoleAPICalled' && (p.type === 'error' || p.type === 'assert')) {
      const text = (p.args || []).map((a) => a.value ?? a.description ?? '').join(' ').slice(0, 500)
      if (!RELOAD_NOISE.test(text)) events.push({ kind: 'console', level: 'error', step: state.current, text })
    } else if (m.method === 'Log.entryAdded' && p.entry?.level === 'error') {
      events.push({ kind: 'console', level: 'error', step: state.current, text: `${p.entry.source}: ${p.entry.text}`.slice(0, 500) })
    }
  }
  const send = (method, params = {}) =>
    new Promise((resolve) => {
      const id = ++nextId
      pending.set(id, resolve)
      ws.send(JSON.stringify({ id, method, params }))
    })
  await send('Runtime.enable')
  await send('Log.enable')
  await send('Page.enable')

  const evaluate = async (expression) => {
    const r = await send('Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true })
    if (r.result?.exceptionDetails) throw new Error(r.result.exceptionDetails.exception?.description || 'evaluate failed')
    return r.result?.result?.value
  }
  let shotN = 0
  const shot = async (label) => {
    const r = await send('Page.captureScreenshot', { format: 'png' })
    if (!r.result?.data) return null
    const file = `feat-${String(++shotN).padStart(3, '0')}-${label.replace(/[^\w.-]+/g, '_')}.png`
    writeFileSync(join(outDir, file), Buffer.from(r.result.data, 'base64'))
    return file
  }
  const click = async (x, y) => {
    await send('Input.dispatchMouseEvent', { type: 'mouseMoved', x, y })
    await send('Input.dispatchMouseEvent', { type: 'mousePressed', x, y, button: 'left', clickCount: 1 })
    await send('Input.dispatchMouseEvent', { type: 'mouseReleased', x, y, button: 'left', clickCount: 1 })
  }
  const clickWhere = async (finder) => {
    let c = null
    for (let i = 0; i < 20; i++) {
      c = await evaluate(`(() => { const el = (${finder})(); if (!el) return null;
        el.scrollIntoView({ block: 'center' }); const r = el.getBoundingClientRect();
        const x = r.x + r.width / 2, y = r.y + r.height / 2; const top = document.elementFromPoint(x, y);
        return { x, y, covered: !!top && !el.contains(top) && !!top.closest('[data-sonner-toaster]') } })()`)
      if (!c || !c.covered) break
      await sleep(500)
    }
    if (!c) return false
    await click(c.x, c.y)
    return true
  }
  const press = async (finder, what) => {
    if (!(await clickWhere(finder))) throw new Error(`no ${what}`)
    await sleep(300)
  }
  const until = async (expr, timeoutMs, everyMs = 500) => {
    const end = Date.now() + timeoutMs
    while (Date.now() < end) {
      try {
        const v = await evaluate(expr)
        if (v) return v
      } catch { /* nothing to do */ }
      await sleep(everyMs)
    }
    return null
  }
  const key = async (k, code, vk, modifiers = 0) => {
    await send('Input.dispatchKeyEvent', { type: 'keyDown', key: k, code, windowsVirtualKeyCode: vk, modifiers })
    await send('Input.dispatchKeyEvent', { type: 'keyUp', key: k, code, windowsVirtualKeyCode: vk, modifiers })
  }
  const typeInto = async (finder, text, what = 'input') => {
    await press(finder, what)
    await key('a', 'KeyA', 65, 2)
    await key('Delete', 'Delete', 46)
    if (text) await send('Input.insertText', { text })
    await sleep(200)
  }
  const toasts = async () =>
    (await evaluate(`[...document.querySelectorAll('[data-sonner-toast]')].map(t => t.innerText.replace(/\\s+/g, ' ').trim()).filter(Boolean)`).catch(() => [])) || []
  const toastLike = (re, timeoutMs = 15000) =>
    until(`[...document.querySelectorAll('[data-sonner-toast]')].map(t => t.innerText.replace(/\\s+/g, ' ').trim()).find(t => ${re}.test(t)) || null`, timeoutMs)
  const mainText = () => evaluate(`(${MAIN})?.innerText || ''`)
  const navTo = async (label) => {
    const ok = await clickWhere(`() => [...document.querySelectorAll('nav button')].find(b => { const s = b.querySelector('span'); return (s ? s.innerText : b.innerText).trim() === ${JSON.stringify(label)} })`)
    if (!ok) throw new Error(`no "${label}" in the sidebar`)
    await sleep(900)
  }
  const closeDialogs = async () => {
    for (let i = 0; i < 3; i++) {
      if (!(await evaluate(`!!(${DIALOG})`).catch(() => false))) return
      await key('Escape', 'Escape', 27)
      await sleep(400)
    }
  }

  const result = { steps: [], projects: [], events }
  const save = () => writeFileSync(join(outDir, 'gui-features.json'), JSON.stringify(result, null, 2))
  const step = async (section, id, title, fn) => {
    state.current = id
    const t = Date.now()
    const entry = { section, id, title, status: 'PASS', message: '', ms: 0, shots: [] }
    try {
      const out = (await fn(entry)) || {}
      entry.message = out.message || ''
    } catch (e) {
      entry.status = e instanceof Skip ? 'SKIP' : e instanceof Warn ? 'WARN' : 'FAIL'
      entry.message = e.message
      if (entry.status === 'FAIL') {
        const s = await shot(`${id}-fail`).catch(() => null)
        if (s) entry.shots.push(s)
      }
    }
    entry.ms = Date.now() - t
    const bad = events.filter((e) => e.step === id && e.kind === 'exception')
    if (bad.length && entry.status === 'PASS') {
      entry.status = 'FAIL'
      entry.message += ` (uncaught exception: ${bad[0].text.slice(0, 160)})`
    }
    const errs = events.filter((e) => e.step === id && e.kind === 'console')
    if (errs.length && entry.status === 'PASS') {
      entry.status = 'WARN'
      entry.message += ` (console error: ${errs[0].text.slice(0, 160)})`
    }
    result.steps.push(entry)
    console.log(`[${id}] ${entry.status} ${entry.message}`)
    await closeDialogs().catch(() => {})
    if (await evaluate(`!!(${DIALOG})`).catch(() => false)) {
      entry.message += ' [a dialog stayed locked open; the page was reloaded to carry on]'
      await send('Page.reload', {})
      await until(`!!document.querySelector('nav button')`, 30000)
      await sleep(1500)
    }
    save()
    return entry
  }
  const passed = (id) => {
    const s = result.steps.find((x) => x.id === id)
    return !!s && (s.status === 'PASS' || s.status === 'WARN')
  }
  const need = (...ids) => {
    for (const id of ids) if (!passed(id)) throw new Skip(`needs ${id}`)
  }

  return {
    send, evaluate, shot, click, clickWhere, press, until, key, typeInto, toasts, toastLike, mainText,
    navTo, closeDialogs, step, need, passed, result, save, close: () => ws.close(),
  }
}
