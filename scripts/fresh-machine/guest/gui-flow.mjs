import { mkdirSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import process from 'node:process'

const [, , outDir, portArg, ...flags] = process.argv
if (!outDir) {
  console.error('usage: node gui-flow.mjs <outDir> [port] [--pick=a,b] [--project=name]')
  process.exit(2)
}
const port = Number(portArg || 9222)
const flag = (name) => flags.find((f) => f.startsWith(`--${name}=`))?.slice(name.length + 3)
const pick = flag('pick') ? flag('pick').split(',').map((s) => s.trim()).filter(Boolean) : null
const projectName = flag('project') || 'fmgui'
const noInstall = flags.includes('--no-install')
mkdirSync(outDir, { recursive: true })

const sleep = (ms) => new Promise((r) => setTimeout(r, ms))
const RELOAD_NOISE = /Couldn't find callback id .* app is reloaded/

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
let current = 'startup'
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
    events.push({ kind: 'exception', step: current, text: d.exception?.description || d.text || 'exception' })
  } else if (m.method === 'Runtime.consoleAPICalled' && (p.type === 'error' || p.type === 'assert')) {
    const text = (p.args || []).map((a) => a.value ?? a.description ?? '').join(' ').slice(0, 500)
    if (!RELOAD_NOISE.test(text)) events.push({ kind: 'console', level: 'error', step: current, text })
  } else if (m.method === 'Log.entryAdded' && p.entry?.level === 'error') {
    events.push({ kind: 'console', level: 'error', step: current, text: `${p.entry.source}: ${p.entry.text}`.slice(0, 500) })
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
let shotN = 0
const shot = async (label) => {
  const r = await send('Page.captureScreenshot', { format: 'png' })
  if (!r.result?.data) return null
  const file = `flow-${String(++shotN).padStart(2, '0')}-${label}.png`
  writeFileSync(join(outDir, file), Buffer.from(r.result.data, 'base64'))
  return file
}
const click = async (x, y) => {
  await send('Input.dispatchMouseEvent', { type: 'mouseMoved', x, y })
  await send('Input.dispatchMouseEvent', { type: 'mousePressed', x, y, button: 'left', clickCount: 1 })
  await send('Input.dispatchMouseEvent', { type: 'mouseReleased', x, y, button: 'left', clickCount: 1 })
}
const clickWhere = async (finder) => {
  const c = await evaluate(`(() => { const el = (${finder})(); if (!el) return null;
    el.scrollIntoView({ block: 'center' }); const r = el.getBoundingClientRect();
    return { x: r.x + r.width / 2, y: r.y + r.height / 2 } })()`)
  if (!c) return false
  await click(c.x, c.y)
  return true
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
const toasts = () =>
  evaluate(`[...document.querySelectorAll('[data-sonner-toast]')].map(t => t.innerText.replace(/\\s+/g, ' ').trim()).filter(Boolean)`)

const DIALOG = `[...document.querySelectorAll('[role=dialog]')].pop()`
const dialogTitle = `(() => { const d = ${DIALOG}; const h = d && d.querySelector('h2, [id*=title]'); return h ? h.innerText.trim() : null })()`
const buttonByText = (scope, test) =>
  `() => [...(${scope}).querySelectorAll('button')].find(b => !b.disabled && (${test})(b.innerText.trim()))`
const navTo = (label) =>
  clickWhere(`() => [...document.querySelectorAll('nav button')].find(b => { const s = b.querySelector('span'); return (s ? s.innerText : b.innerText).trim() === ${JSON.stringify(label)} })`)

const result = { steps: [], wizard: null, services: null, project: null, events }
class Skip extends Error {}
class Warn extends Error {}
const step = async (id, title, fn) => {
  current = id
  const t = Date.now()
  const entry = { id, title, status: 'PASS', message: '', ms: 0, shots: [] }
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
  result.steps.push(entry)
  console.log(`[${id}] ${entry.status} ${entry.message}`)
  writeFileSync(join(outDir, 'gui-flow.json'), JSON.stringify(result, null, 2))
  return entry
}
const need = (...ids) => {
  for (const id of ids) {
    const s = result.steps.find((x) => x.id === id)
    if (!s || s.status === 'FAIL' || s.status === 'SKIP') throw new Skip(`needs ${id}`)
  }
}

await send('Runtime.enable')
await send('Log.enable')
await send('Page.enable')

await step('launch', 'The window renders', async (e) => {
  if (!(await until(`!!document.querySelector('nav button')`, 30000))) throw new Error('the sidebar never rendered')
  e.shots.push(await shot('launch'))
  return { message: 'sidebar rendered' }
})

let wizardAuto = false
await step('wizard.opens-itself', 'The setup wizard opens by itself on a fresh install', async (e) => {
  need('launch')
  wizardAuto = !!(await until(`${dialogTitle} === 'Welcome to Kaarrot'`, 10000))
  if (wizardAuto) return { message: 'opened on first launch' }
  e.shots.push(await shot('no-wizard'))
  throw new Error('nothing opened: a new user lands on Overview with every service stopped and no prompt to install anything')
})

await step('wizard.open', 'Open the setup wizard', async (e) => {
  need('launch')
  if (wizardAuto) return { message: 'already open' }
  if (!(await navTo('Settings'))) throw new Error('no Settings entry in the sidebar')
  await sleep(800)
  if (!(await clickWhere(buttonByText('document.querySelector("main")', (t) => t === 'Install components'))))
    throw new Error('no "Install components" button on the Settings screen')
  if (!(await until(`${dialogTitle} === 'Welcome to Kaarrot'`, 10000))) throw new Error('the wizard did not open')
  e.shots.push(await shot('wizard-welcome'))
  return { message: 'Settings > Install components' }
})

await step('wizard.choose', 'Choose components', async (e) => {
  need('wizard.open')
  if (!(await clickWhere(buttonByText(DIALOG, (t) => t === 'Next')))) throw new Error('no Next button on the welcome page')
  const loaded = await until(
    `(() => { const d = ${DIALOG}; if (!d) return null;
      if (/couldn't read its list/i.test(d.innerText)) return 'error';
      return d.querySelectorAll('[role=switch]').length ? 'ok' : null })()`,
    30000,
  )
  if (loaded !== 'ok') throw new Error(loaded === 'error' ? 'Kaarrot could not read its component list' : 'the component list never loaded')
  const readSwitches = `[...(${DIALOG}).querySelectorAll('[role=switch]')].map(s => ({
      name: (s.getAttribute('aria-label') || '').replace(/^(Re)?[Ii]nstall /, ''),
      on: s.getAttribute('aria-checked') === 'true' || s.hasAttribute('data-checked') }))`
  const defaults = await evaluate(readSwitches)
  if (pick) {
    for (const s of defaults) {
      if (s.on !== pick.includes(s.name)) {
        await clickWhere(`() => [...(${DIALOG}).querySelectorAll('[role=switch]')].find(x => (x.getAttribute('aria-label') || '').endsWith(' ' + ${JSON.stringify(s.name)}))`)
        await sleep(150)
      }
    }
  }
  const chosen = (await evaluate(readSwitches)).filter((s) => s.on).map((s) => s.name)
  result.wizard = { defaults: defaults.filter((s) => s.on).map((s) => s.name), offered: defaults.map((s) => s.name), chosen, components: {} }
  e.shots.push(await shot('wizard-choose'))
  if (chosen.length === 0) throw new Error('nothing selected')
  return { message: `${chosen.length} chosen: ${chosen.join(', ')}${pick ? '' : ' (the wizard defaults)'}` }
})

await step('wizard.install', 'Download and install them from the wizard', async (e) => {
  need('wizard.choose')
  if (noInstall) throw new Skip('--no-install')
  if (!(await clickWhere(buttonByText(DIALOG, (t) => /^Install\s*\d+$/.test(t))))) throw new Error('no Install button')
  const comps = result.wizard.components
  const readRows = `[...(${DIALOG}).querySelectorAll('.rounded-lg')].map(r => {
      const n = r.querySelector('.font-mono'); const s = r.querySelector(':scope > span');
      if (!n || !s) return null;
      const m = n.innerText.trim().match(/^(\\S+) (\\S+)$/); if (!m) return null;
      const d = r.querySelector('.text-muted-foreground');
      return { name: m[1], version: m[2], status: s.innerText.trim(), detail: d ? d.innerText.trim() : '' } }).filter(Boolean)`
  const end = Date.now() + 60 * 60 * 1000
  let lastShot = Date.now()
  let title = null
  while (Date.now() < end) {
    await sleep(2000)
    let rows = []
    try {
      rows = await evaluate(readRows)
    } catch {
      continue
    }
    const now = Date.now()
    for (const r of rows) {
      const c = (comps[r.name] ??= { version: r.version, state: 'waiting', startedMs: null, seconds: null, detail: '' })
      const state = r.status === 'installed' ? 'installed' : r.status === 'failed' ? 'failed'
        : r.status === 'stopped' ? 'stopped' : r.status === 'skipped' ? 'skipped' : r.status === 'waiting' ? 'waiting' : 'installing'
      if (state === 'installing' && c.startedMs === null) c.startedMs = now
      if (['installed', 'failed', 'stopped', 'skipped'].includes(state) && c.seconds === null) {
        c.seconds = c.startedMs === null ? 0 : Math.round((now - c.startedMs) / 1000)
        e.shots.push(await shot(`wizard-${r.name}-${state}`))
      }
      c.state = state
      c.phase = state === 'installing' ? r.status : ''
      if (r.detail) c.detail = r.detail
    }
    if (now - lastShot > 60000) {
      e.shots.push(await shot('wizard-progress'))
      lastShot = now
    }
    title = await evaluate(dialogTitle).catch(() => null)
    if (['Installed', 'Finished with errors', 'Stopped'].includes(title)) break
  }
  e.shots.push(await shot('wizard-finished'))
  for (const c of Object.values(comps)) delete c.startedMs
  const failed = Object.entries(comps).filter(([, c]) => c.state !== 'installed')
  const okCount = Object.values(comps).filter((c) => c.state === 'installed').length
  if (!['Installed', 'Finished with errors', 'Stopped'].includes(title)) throw new Error(`still installing after 60 minutes (${okCount} installed)`)
  if (failed.length) {
    throw new Error(`${title}: ${okCount} installed; ` + failed.map(([n, c]) => `${n} ${c.state}${c.detail ? ` (${c.detail})` : ''}`).join('; '))
  }
  return { message: `all ${okCount} installed` }
})

await step('wizard.trust', 'Trust Kaarrot for HTTPS, from the wizard', async (e) => {
  need('wizard.install')
  const offered = await until(`/Trust Kaarrot for HTTPS/.test((${DIALOG})?.innerText || '')`, 5000)
  if (!offered) throw new Skip('the wizard did not offer it (already trusted, or setup did not finish)')
  if (!(await clickWhere(buttonByText(DIALOG, (t) => t === 'Trust')))) throw new Error('no Trust button')
  const t = Date.now()
  const gone = await until(`!/Trust Kaarrot for HTTPS/.test((${DIALOG})?.innerText || '')`, 60000, 1000)
  e.shots.push(await shot('wizard-trust'))
  const notes = (await toasts()) || []
  if (!gone) throw new Error(`still offered after 60 s${notes.length ? `: ${notes.join(' / ')}` : ''}`)
  const err = notes.find((n) => /couldn't trust/i.test(n))
  if (err) throw new Error(err)
  return { message: `trusted in ${Math.round((Date.now() - t) / 1000)} s` }
})

await step('wizard.done', 'Close the wizard', async () => {
  need('wizard.open')
  await clickWhere(buttonByText(DIALOG, (t) => t === 'Done' || t === 'Skip setup'))
  if (!(await until(`!document.querySelector('[role=dialog]')`, 5000))) throw new Error('the wizard stayed open')
  return { message: 'closed' }
})

const readServices = `[...document.querySelectorAll('main *')].filter(el => el.children.length === 0 && /^:\\d+ · /.test(el.textContent.trim()))
  .map(el => { const card = el.parentElement; const name = [...card.querySelectorAll('*')].map(x => x.textContent.trim()).find(t => t && !t.startsWith(':'));
    const [portPart, state] = el.textContent.trim().split(' · '); return { name, port: Number(portPart.slice(1)), state } })`

await step('services.start', 'Start all from Overview', async (e) => {
  need('launch')
  await navTo('Overview')
  await sleep(1000)
  const label = await evaluate(`[...document.querySelectorAll('main button')].map(b => b.innerText.trim()).find(t => /^(Start|Stop) all$/.test(t)) || null`)
  if (!label) throw new Error('no Start all button on Overview')
  const CARD = { apache: 'Apache', nginx: 'Nginx', mysql: 'MySQL', mariadb: 'MariaDB', postgres: 'PostgreSQL' }
  const installed = Object.entries(result.wizard?.components || {}).filter(([, c]) => c.state === 'installed').map(([n]) => n)
  const expected = [...new Set(installed.map((n) => (n.startsWith('php-') ? 'PHP' : CARD[n])).filter(Boolean))]
  if (label === 'Start all') await clickWhere(buttonByText('document.querySelector("main")', (t) => t === 'Start all'))
  const end = Date.now() + 180000
  let rows = []
  while (Date.now() < end) {
    await sleep(2000)
    rows = (await evaluate(readServices).catch(() => [])) || []
    if (expected.length && expected.every((name) => rows.find((r) => r.name === name)?.state === 'running')) break
  }
  await sleep(2000)
  rows = (await evaluate(readServices).catch(() => rows)) || rows
  result.services = rows
  e.shots.push(await shot('overview-started'))
  await navTo('Services')
  await sleep(1500)
  e.shots.push(await shot('services-screen'))
  const notes = (await toasts()) || []
  const summary = rows.map((r) => `${r.name} ${r.state}`).join(', ')
  if (!expected.length) throw new Skip(`nothing was installed to start (${summary})`)
  const down = expected.filter((name) => rows.find((r) => r.name === name)?.state !== 'running')
  if (down.length) throw new Error(`not running after Start all: ${down.join(', ')} | ${summary}${notes.length ? ` | ${notes.join(' / ')}` : ''}`)
  const errs = notes.filter((n) => /fail|error|couldn't|could not|in use/i.test(n))
  if (errs.length) throw new Warn(`${summary} | ${errs.join(' / ')}`)
  return { message: summary }
})

await step('project.create', `Create ${projectName}.test with New project`, async (e) => {
  need('launch')
  await navTo('Projects')
  await sleep(1000)
  if (!(await clickWhere(buttonByText('document.querySelector("main")', (t) => /New project$/.test(t))))) throw new Error('no New project button')
  if (!(await until(`${dialogTitle} === 'New project'`, 5000))) throw new Error('the New project dialog did not open')
  if (!(await clickWhere(`() => (${DIALOG}).querySelector('input[placeholder="my-app"]')`))) throw new Error('no Project name field')
  await send('Input.insertText', { text: projectName })
  if (!(await clickWhere(`() => [...(${DIALOG}).querySelectorAll('button')].find(b => b.innerText.trim().startsWith('Blank'))`)))
    throw new Error('no Blank template')
  await sleep(500)
  const form = await evaluate(`(() => { const d = ${DIALOG};
    const folder = [...d.querySelectorAll('span')].map(s => s.innerText.trim()).find(t => t.startsWith('Folder: '));
    const php = d.querySelector('[aria-label="PHP version for the new project"]');
    const sslEl = d.querySelector('#new-project-ssl');
    const ssl = sslEl && (sslEl.closest('[role=switch]') || sslEl);
    const create = [...d.querySelectorAll('button')].find(b => b.innerText.trim() === 'Create project');
    const tpl = [...d.querySelectorAll('button')].find(b => /border-primary/.test(b.className) && b.querySelector('div'));
    return { template: tpl ? tpl.querySelector('div').innerText.trim() : null, folder: folder ? folder.slice(8) : null, php: php ? php.innerText.trim() : null,
      ssl: ssl ? (ssl.getAttribute('aria-checked') === 'true' || ssl.hasAttribute('data-checked') || sslEl.checked === true) : null,
      canCreate: !!create && !create.disabled, note: (d.innerText.match(/Kaarrot needs a PHP runtime[^.]*\\./) || [''])[0] } })()`)
  result.project = { name: projectName, template: form.template, folder: form.folder, php: form.php, ssl: form.ssl }
  e.shots.push(await shot('new-project'))
  if (!form.canCreate) throw new Error(`Create project is disabled${form.note ? `: ${form.note}` : ''}`)
  await clickWhere(buttonByText(DIALOG, (t) => t === 'Create project'))
  const t = Date.now()
  const named = `[...document.querySelectorAll('main *')].find(el => el.children.length === 0 && el.textContent.trim() === ${JSON.stringify(projectName)})`
  const outcome = await until(`(() => { const t = ${dialogTitle}; if (t && t.startsWith('Created')) return t;
    return !document.querySelector('[role=dialog]') && ${named} ? 'listed' : null })()`, 300000, 1000)
  e.shots.push(await shot('project-created'))
  if (!outcome) {
    const notes = (await toasts()) || []
    throw new Error(`no result after 5 minutes${notes.length ? `: ${notes.join(' / ')}` : ''}`)
  }
  if (outcome === 'listed') {
    const row = await evaluate(`(() => { let r = ${named};
      for (let i = 0; i < 6 && r && !r.innerText.includes('.test'); i++) r = r.parentElement;
      return r ? r.innerText.split(String.fromCharCode(10)).map(x => x.trim()).filter(Boolean).join(' | ') : '' })()`)
    const address = row.split(' | ').find((x) => x.endsWith('.test')) || `${projectName}.test`
    result.project.domain = address.replace(/^https?:\/\//, '')
    result.project.outcome = row
    result.project.seconds = Math.round((Date.now() - t) / 1000)
    return { message: `${result.project.domain} (${form.template}) listed in ${result.project.seconds} s: ${row}` }
  }
  const detail = await evaluate(`(${DIALOG}).innerText.replace(/\\s+/g, ' ').slice(0, 600)`)
  const domain = (outcome.match(/Created (\S+)/) || detail.match(/(\S+\.test)/) || [])[1] || `${projectName}.test`
  result.project.domain = domain
  result.project.outcome = detail
  result.project.seconds = Math.round((Date.now() - t) / 1000)
  await clickWhere(buttonByText(DIALOG, (t) => t === 'Done'))
  await sleep(500)
  if (outcome === 'Created, with warnings') throw new Warn(detail)
  return { message: `${domain} (${form.template}) in ${result.project.seconds} s, PHP ${form.php}, SSL ${form.ssl ? 'on' : 'off'}` }
})

writeFileSync(join(outDir, 'gui-flow.json'), JSON.stringify(result, null, 2))
const counts = result.steps.reduce((a, s) => ((a[s.status] = (a[s.status] || 0) + 1), a), {})
console.log(`flow done: ${JSON.stringify(counts)}`)
ws.close()
