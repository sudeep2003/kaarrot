import { writeFileSync, mkdirSync, existsSync } from 'node:fs'
import { join } from 'node:path'
import http from 'node:http'
import process from 'node:process'
import { connect, sleep, Skip, Warn, DIALOG, dialogTitle, MAIN, buttonByText, bySelector } from './cdp.mjs'
import { projectsSection } from './gui-features-projects.mjs'

const [, , outDir, portArg, ...flags] = process.argv
if (!outDir) {
  console.error('usage: node gui-features.mjs <outDir> [port] --root=<dir> --base=<name> [--only=a,b] [--skip=a,b]')
  process.exit(2)
}
const flag = (name) => flags.find((f) => f.startsWith(`--${name}=`))?.slice(name.length + 3)
const port = Number(portArg || 9222)
const root = flag('root') || 'C:\\Users\\WDAGUtilityAccount\\Kaarrot'
const base = flag('base') || 'fmtest'
const only = flag('only') ? flag('only').split(',') : null
const skip = flag('skip') ? flag('skip').split(',') : []
const want = (s) => (only ? only.includes(s) : s !== 'quit' && !skip.includes(s))

const k = await connect(port, outDir)
const { evaluate, shot, press, until, key, typeInto, toasts, toastLike, mainText, navTo, step, need, passed, result } = k
await k.closeDialogs()

const get = (url, timeoutMs = 20000) =>
  new Promise((resolve) => {
    const req = http.get(url, { timeout: timeoutMs }, (res) => {
      let body = ''
      res.setEncoding('utf8')
      res.on('data', (d) => (body += d))
      res.on('end', () => resolve({ status: res.statusCode, body, headers: res.headers }))
    })
    req.on('timeout', () => req.destroy(new Error('timed out')))
    req.on('error', (e) => resolve({ status: 0, body: '', error: e.message }))
  })
const siteFile = (project, name, php) => {
  const dir = join(root, project)
  if (!existsSync(dir)) throw new Error(`project folder not found: ${dir}`)
  writeFileSync(join(dir, name), php)
}
const probe = async (query = '') => {
  siteFile(base, 'fm-info.php', `<?php header('Content-Type: application/json'); echo json_encode([
    'php' => PHP_VERSION,
    'memory_limit' => ini_get('memory_limit'),
    'ext' => isset($_GET['ext']) ? extension_loaded($_GET['ext']) : null,
  ]);`)
  const r = await get(`http://${base}.test/fm-info.php${query}`)
  try {
    return { ...JSON.parse(r.body), status: r.status }
  } catch {
    return { status: r.status, raw: r.body.slice(0, 200), error: r.error }
  }
}
const rowOf = (text) =>
  `(() => { const t = [...document.querySelectorAll('main *')].find(el => el.children.length === 0 && el.textContent.trim() === ${JSON.stringify(text)});
    let r = t; for (let i = 0; i < 8 && r && r.querySelectorAll('button').length === 0; i++) r = r.parentElement; return r })()`
const inRow = (text, test) => `() => { const r = ${rowOf(text)}; return r && [...r.querySelectorAll('button')].find(b => !b.disabled && (${test})(b)) }`
const confirm = async (label) => {
  if (!(await until(`${dialogTitle} === 'Are you sure?'`, 5000))) throw new Error('no confirmation dialog')
  await press(buttonByText(DIALOG, `(t) => t === ${JSON.stringify(label)}`), `"${label}" in the confirmation`)
}
const serviceState = (name) =>
  evaluate(`(() => { const r = ${rowOf(name)}; const m = r && r.innerText.match(/:\\d+\\s*·\\s*(\\w[\\w ]*)/); return m ? m[1].trim() : null })()`)

if (want('shell')) {
  await step('Shell', 'shell.theme', 'Toggle the theme from the title bar, and back', async (e) => {
    const before = await evaluate(`document.documentElement.classList.contains('dark')`)
    await press(`() => document.querySelector('button[title="Toggle theme"]')`, 'Toggle theme button')
    await sleep(400)
    const flipped = await evaluate(`document.documentElement.classList.contains('dark')`)
    e.shots.push(await shot('theme-toggled'))
    await key('t', 'KeyT', 84, 2)
    await sleep(400)
    const back = await evaluate(`document.documentElement.classList.contains('dark')`)
    if (flipped === before) throw new Error('the title-bar button did not change the theme')
    if (back !== before) throw new Error('Ctrl+T did not change it back')
    return { message: `dark=${before} -> ${flipped} -> ${back} (button, then Ctrl+T)` }
  })

  await step('Shell', 'shell.palette', 'Command palette: open with Ctrl+K and go to a screen', async (e) => {
    await key('k', 'KeyK', 75, 2)
    if (!(await until(`!!document.querySelector('[cmdk-input]')`, 3000))) throw new Error('Ctrl+K opened nothing')
    await k.send('Input.insertText', { text: 'Doctor' })
    await sleep(400)
    e.shots.push(await shot('palette'))
    await key('Enter', 'Enter', 13)
    if (!(await until(`/Doctor/.test(document.querySelector('main h1')?.innerText || '')`, 4000))) throw new Error('Enter did not go to Doctor')
    return { message: 'Ctrl+K, "Doctor", Enter: on Doctor' }
  })

  await step('Shell', 'shell.tray-popover', 'Tray popover in the title bar lists the services', async (e) => {
    await press(`() => document.querySelector('button[title="System tray"]')`, 'System tray button')
    const ok = await until(`/Kaarrot tray/i.test(document.body.innerText) && /Start all services/.test(document.body.innerText)`, 3000)
    e.shots.push(await shot('tray-popover'))
    await key('Escape', 'Escape', 27)
    if (!ok) throw new Error('the popover did not show "Kaarrot tray" with its actions')
    return { message: 'opened, lists services and actions' }
  })
}

if (want('overview')) {
  await step('Overview', 'overview.cards', 'Overview cards lead to their screens', async (e) => {
    await navTo('Overview')
    e.shots.push(await shot('overview'))
    const visited = []
    for (const [card, screen] of [['services running', 'Services'], ['projects ·', 'Projects'], ['emails caught locally', 'Mail']]) {
      await navTo('Overview')
      await press(`() => [...document.querySelectorAll('main button')].find(b => b.innerText.includes(${JSON.stringify(card)}))`, `"${card}" card`)
      if (!(await until(`(document.querySelector('main h1')?.innerText || '').startsWith(${JSON.stringify(screen)})`, 3000)))
        throw new Error(`the "${card}" card did not open ${screen}`)
      visited.push(screen)
    }
    return { message: visited.join(', ') }
  })
}

if (want('services')) {
  const stack = ['Apache', 'Nginx', 'MySQL', 'PHP']
  await step('Services', 'services.stop-all', 'Stop all', async (e) => {
    await navTo('Services')
    await press(buttonByText(MAIN, (t) => t === 'Stop all'), 'Stop all button')
    const t = await toastLike(/All services stopped|still running|couldn't stop/i, 60000)
    e.shots.push(await shot('stopped-all'))
    const states = {}
    for (const s of stack) states[s] = await serviceState(s)
    const up = stack.filter((s) => states[s] === 'running')
    if (up.length) throw new Error(`still running: ${up.join(', ')} (${t || 'no toast'})`)
    return { message: `${t}; ${JSON.stringify(states)}` }
  })

  await step('Services', 'services.start-all', 'Start all', async (e) => {
    need('services.stop-all')
    await press(buttonByText(MAIN, (t) => t === 'Start all'), 'Start all button')
    const t = await toastLike(/services are running|couldn't start/i, 120000)
    await sleep(1500)
    e.shots.push(await shot('started-all'))
    const states = {}
    for (const s of stack) states[s] = await serviceState(s)
    const down = stack.filter((s) => states[s] !== 'running')
    if (down.length) throw new Error(`not running: ${down.join(', ')} (${t || 'no toast'})`)
    return { message: `${t}; ${JSON.stringify(states)}` }
  })

  await step('Services', 'services.toggle', 'Stop and start one service (Nginx) from its row', async () => {
    await navTo('Services')
    await press(inRow('Nginx', (b) => b.innerText.trim() === 'Stop'), 'Stop on the Nginx row')
    const stopped = await until(`(${rowOf('Nginx')})?.innerText.includes('stopped')`, 30000)
    await press(inRow('Nginx', (b) => b.innerText.trim() === 'Start'), 'Start on the Nginx row')
    const started = await until(`(${rowOf('Nginx')})?.innerText.includes('running')`, 30000)
    const page = await get(`http://${base}.test:8080/`)
    if (!stopped) throw new Error('Nginx did not stop')
    if (!started) throw new Error(`Nginx did not start again ${(await toasts()).join(' / ')}`)
    return { message: `stopped, started; :8080 answers ${page.status}` }
  })

  await step('Services', 'services.restart', 'Restart Apache from its row', async () => {
    await press(inRow('Apache', (b) => b.title === 'Restart'), 'Restart on the Apache row')
    await sleep(1500)
    const running = await until(`(${rowOf('Apache')})?.innerText.includes('running')`, 30000)
    const page = await get(`http://${base}.test/`)
    if (!running) throw new Error(`Apache is not running after Restart ${(await toasts()).join(' / ')}`)
    return { message: `running; :80 answers ${page.status}` }
  })

  await step('Services', 'services.log', 'Pick a service and see its log', async (e) => {
    await press(`() => [...document.querySelectorAll('main [title="Show this service\\'s log"]')].find(el => el.innerText.includes('MySQL'))`, 'MySQL row')
    await sleep(1500)
    const log = await evaluate(`document.querySelector('[role=log]')?.innerText || ''`)
    e.shots.push(await shot('service-log'))
    if (!log.trim() || /No output from/.test(log)) throw new Warn('no log lines shown for MySQL')
    return { message: `${log.split('\n').length} lines` }
  })

  const editConfig = async (row, transform) => {
    await navTo('Services')
    await press(inRow(row, (b) => b.title === 'Config'), `Config on the ${row} row`)
    const area = `() => (${DIALOG})?.querySelector('textarea')`
    if (!(await until(`!!(${DIALOG})?.querySelector('textarea')`, 8000))) throw new Error('no config editor')
    const text = await evaluate(`(${DIALOG}).querySelector('textarea').value`)
    await typeInto(area, transform(text), 'config text')
    await press(buttonByText(DIALOG, (t) => t === 'Save & restart'), 'Save & restart')
    return text
  }
  let nginxOriginal = null
  await step('Services', 'services.config', 'Edit the Nginx config: Save & restart', async (e) => {
    nginxOriginal = await editConfig('Nginx', (t) => `${t}\n# kaarrot fresh-machine test\n`)
    await sleep(1000)
    e.shots.push(await shot('config-after-save'))
    const after = await evaluate(`(() => { const d = ${DIALOG}; return d ? d.innerText.replace(/\\s+/g, ' ').slice(-200) : 'no dialog open' })()`).catch(() => '?')
    const t = await toastLike(/Saved|didn't restart/, 30000)
    e.shots.push(await shot('config-saved'))
    if (!t || !/restarted with the new config/.test(t)) throw new Error(`${t || 'no result'}; 1 s after Save: ${after}`)
    return { message: t }
  })

  await step('Services', 'services.config-broken', 'Save a broken Nginx config: the server must keep serving', async (e) => {
    need('services.config')
    await editConfig('Nginx', (t) => `${t}\nthis_is_not_a_directive on;\n`)
    const t = await toastLike(/Saved|didn't restart|Not saved/, 30000)
    const alert = await evaluate(`(${DIALOG})?.querySelector('[role=alert]')?.innerText || ''`).catch(() => '')
    e.shots.push(await shot('config-broken'))
    await k.closeDialogs()
    const state = await serviceState('Nginx')
    const page = await get(`http://${base}.test:8080/`)
    if (state !== 'running' || page.status === 0) {
      throw new Error(`a broken config took Nginx down: state ${state}, :8080 ${page.status || page.error}; Kaarrot said "${alert || t}"`)
    }
    return { message: `refused or survived: ${alert || t}` }
  })

  await step('Services', 'services.config-restore', 'Put the Nginx config back', async () => {
    if (nginxOriginal === null) throw new Skip('nothing was changed')
    await editConfig('Nginx', () => nginxOriginal)
    const t = await toastLike(/Saved|didn't restart/, 30000)
    await k.closeDialogs()
    if (await serviceState('Nginx') !== 'running') {
      await press(inRow('Nginx', (b) => b.innerText.trim() === 'Start'), 'Start on the Nginx row').catch(() => {})
      await until(`(${rowOf('Nginx')})?.innerText.includes('running')`, 30000)
    }
    return { message: `${t}; Nginx ${await serviceState('Nginx')}` }
  })
}

if (want('php')) {
  await step('PHP', 'php.versions', 'PHP screen lists the installed versions', async (e) => {
    await navTo('PHP')
    e.shots.push(await shot('php'))
    const text = await mainText()
    const versions = [...new Set(text.match(/\b8\.\d+\b/g) || [])]
    if (versions.length < 2) throw new Error(`only ${versions.join(', ') || 'no'} versions listed`)
    return { message: versions.join(', ') }
  })

  await step('PHP', 'php.use', 'Make another version the default with Use, and back', async () => {
    const active = await evaluate(`(() => { const r = [...document.querySelectorAll('main *')].find(el => el.children.length === 0 && el.textContent.trim() === 'active'); let x = r; for (let i = 0; i < 6 && x && !/8\\.\\d/.test(x.innerText); i++) x = x.parentElement; return x ? (x.innerText.match(/8\\.\\d+/) || [null])[0] : null })()`)
    await press(`() => [...document.querySelectorAll('main button')].find(b => b.innerText.trim() === 'Use')`, 'a Use button')
    await sleep(1200)
    const now = await evaluate(`(() => { const r = [...document.querySelectorAll('main *')].find(el => el.children.length === 0 && el.textContent.trim() === 'active'); let x = r; for (let i = 0; i < 6 && x && !/8\\.\\d/.test(x.innerText); i++) x = x.parentElement; return x ? (x.innerText.match(/8\\.\\d+/) || [null])[0] : null })()`)
    if (!now || now === active) throw new Error(`the active version stayed ${active} ${(await toasts()).join(' / ')}`)
    if (active) {
      await press(inRow(active, (b) => b.innerText.trim() === 'Use'), `Use on PHP ${active}`).catch(() => {})
      await sleep(1000)
    }
    return { message: `${active} -> ${now} -> back` }
  })

  await step('PHP', 'php.extension', 'Switch an extension on for the project\'s PHP, see it load, switch it off', async (e) => {
    const before = await probe('?ext=intl')
    if (before.status !== 200) throw new Error(`probe page: HTTP ${before.status} ${before.raw || before.error || ''}`)
    const ver = before.php.split('.').slice(0, 2).join('.')
    await navTo('PHP')
    await press(`() => [...document.querySelectorAll('main [role=group][aria-label="PHP version"] button')].find(b => b.innerText.trim() === ${JSON.stringify(ver)})`, `PHP ${ver} in the extensions version picker`)
    await typeInto(`() => document.querySelector('main input[aria-label="Filter extensions"]')`, 'intl', 'Filter extensions')
    const chip = `() => document.querySelector('main [role=switch][aria-label="intl for PHP ${ver}"]')`
    const was = await evaluate(`(${chip})()?.getAttribute('aria-checked')`)
    if (was === null || was === undefined) throw new Error(`no intl chip for PHP ${ver}`)
    await press(chip, 'intl chip')
    const t1 = await toastLike(/intl (on|off) for PHP|didn't load intl|Couldn't switch intl/, 30000)
    await sleep(1500)
    const mid = await probe('?ext=intl')
    e.shots.push(await shot('extension'))
    await press(chip, 'intl chip')
    const t2 = await toastLike(/intl (on|off) for PHP|Couldn't switch intl/, 30000)
    await sleep(1500)
    const after = await probe('?ext=intl')
    if (mid.ext === before.ext) throw new Error(`intl stayed ${before.ext} on PHP ${before.php} (${t1})`)
    if (after.ext !== before.ext) throw new Error(`switching back left intl ${after.ext} (${t2})`)
    return { message: `intl ${before.ext} -> ${mid.ext} -> ${after.ext} on PHP ${before.php} (${t1} / ${t2})` }
  })

  await step('PHP', 'php.ini', 'php.ini overrides: set memory_limit, see it applied; a bad line is refused', async (e) => {
    await navTo('PHP')
    await press(buttonByText(MAIN, (t) => t === 'Edit overrides'), 'Edit overrides')
    const area = `() => (${DIALOG})?.querySelector('textarea[aria-label="php.ini overrides"]')`
    if (!(await until(`!!(${area})()`, 8000))) throw new Error('no php.ini overrides editor')
    const original = await evaluate(`(${area})().value`)
    await typeInto(area, 'this line is not a setting', 'php.ini overrides')
    await press(buttonByText(DIALOG, (t) => t === 'Save & restart'), 'Save & restart')
    const refused = await until(`(${DIALOG})?.querySelector('[role=alert]')?.innerText || null`, 8000)
    e.shots.push(await shot('ini-refused'))
    await typeInto(area, `${original ? `${original}\n` : ''}memory_limit = 333M`, 'php.ini overrides')
    await press(buttonByText(DIALOG, (t) => t === 'Save & restart'), 'Save & restart')
    const t = await toastLike(/Saved|didn't restart/, 30000)
    await sleep(2000)
    const p = await probe()
    await press(buttonByText(MAIN, (t2) => t2 === 'Edit overrides'), 'Edit overrides')
    if (await until(`!!(${area})()`, 8000)) {
      await typeInto(area, original, 'php.ini overrides')
      await press(buttonByText(DIALOG, (x) => x === 'Save & restart'), 'Save & restart')
      await toastLike(/Saved|didn't restart/, 30000)
    }
    if (!refused) throw new Error('a line that is not a setting was saved without complaint')
    if (p.memory_limit !== '333M') throw new Error(`memory_limit is ${p.memory_limit} after saving 333M (${t})`)
    return { message: `refused: "${refused.slice(0, 90)}"; saved: memory_limit=${p.memory_limit}` }
  })
}

if (want('node')) {
  await step('Node.js', 'node.use', 'Switch the default Node.js version with Use, and back', async (e) => {
    await navTo('Node.js')
    e.shots.push(await shot('node'))
    const versions = [...new Set([...(await mainText()).matchAll(/\b(\d{2})\s+(active|installed)\b/g)].map((m) => m[1]))]
    if (versions.length < 2) throw new Skip(`only ${versions.join(', ') || 'no'} Node versions installed`)
    const activeNow = `(document.querySelector('main')?.innerText.match(/\\b(\\d{2})\\s+active\\b/) || [])[1] || null`
    const activeBefore = await evaluate(activeNow)
    await press(`() => [...document.querySelectorAll('main button')].find(b => b.innerText.trim() === 'Use')`, 'a Use button')
    await sleep(1200)
    const activeAfter = await evaluate(activeNow)
    if (activeAfter === activeBefore) throw new Error(`still ${activeBefore} ${(await toasts()).join(' / ')}`)
    await press(`() => [...document.querySelectorAll('main button')].find(b => b.innerText.trim() === 'Use')`, 'a Use button').catch(() => {})
    return { message: `${activeBefore} -> ${activeAfter} -> back` }
  })
}

if (want('projects')) await projectsSection({ k, get, siteFile, root, base, rowOf, inRow, confirm })

if (want('database')) {
  const dbName = 'fm_gui_db'
  await step('Database', 'db.create', 'Create a database', async (e) => {
    await navTo('Database')
    await typeInto(`() => document.querySelector('main input[aria-label="Name for a new database"]')`, dbName, 'new database name')
    await press(buttonByText(MAIN, (t) => t === 'Create'), 'Create')
    const listed = await until(`[...document.querySelectorAll('main .font-mono')].some(el => el.innerText.trim() === ${JSON.stringify(dbName)})`, 15000)
    e.shots.push(await shot('db-created'))
    if (!listed) throw new Error(`${dbName} is not in the list ${(await toasts()).join(' / ')}`)
    return { message: `${dbName} listed` }
  })

  await step('Database', 'db.backup', 'Back up now', async () => {
    await press(buttonByText(MAIN, (t) => t === 'Back up now'), 'Back up now')
    const t = await toastLike(/Backed up to|Backup failed/, 120000)
    if (!t || !/Backed up to/.test(t)) throw new Error(t || 'no result after 2 minutes')
    return { message: t }
  })

  await step('Database', 'db.drop', 'Drop the database (with confirmation)', async () => {
    need('db.create')
    await press(inRow(dbName, (b) => b.innerText.trim() === 'Drop'), `Drop on ${dbName}`)
    await confirm('Drop')
    const gone = await until(`![...document.querySelectorAll('main .font-mono')].some(el => el.innerText.trim() === ${JSON.stringify(dbName)})`, 15000)
    if (!gone) throw new Error(`${dbName} is still listed ${(await toasts()).join(' / ')}`)
    return { message: 'dropped' }
  })

  await step('Database', 'db.phpmyadmin', 'Open phpMyAdmin; the page answers', async () => {
    const button = await evaluate(`[...document.querySelectorAll('main button')].some(b => b.innerText.trim() === 'Open phpMyAdmin')`)
    if (!button) throw new Error('no Open phpMyAdmin button')
    await press(buttonByText(MAIN, (t) => t === 'Open phpMyAdmin'), 'Open phpMyAdmin')
    const t = await toastLike(/phpMyAdmin opened|Apache|phpMyAdmin/, 15000)
    const page = await get('http://localhost/phpmyadmin/')
    if (page.status !== 200 || !/phpMyAdmin/i.test(page.body)) {
      throw new Error(`http://localhost/phpmyadmin/ answered ${page.status || page.error}${/not found|404/i.test(page.body) ? ' (not installed?)' : ''}; Kaarrot said "${t}"`)
    }
    return { message: `${t}; the page answers 200` }
  })
}

if (want('ssl')) {
  await step('SSL', 'ssl.list', 'SSL screen: trusted CA, a certificate per HTTPS project', async (e) => {
    await navTo('SSL')
    e.shots.push(await shot('ssl'))
    const text = await mainText()
    if (!/trusted by this computer/.test(text)) throw new Error('the CA is not shown as trusted')
    if (!text.includes(`${base}.test`)) throw new Error(`no certificate row for ${base}.test`)
    return { message: `CA trusted; ${(text.match(/\.test/g) || []).length} .test entries` }
  })

  await step('SSL', 'ssl.details', 'Certificate details', async (e) => {
    await press(inRow(`${base}.test`, (b) => b.innerText.trim() === 'Details'), `Details on ${base}.test`)
    if (!(await until(`${dialogTitle}?.startsWith('Certificate')`, 8000))) throw new Error('no certificate dialog')
    await sleep(1000)
    const body = await evaluate(`(${DIALOG}).innerText`)
    e.shots.push(await shot('cert-details'))
    if (!/Kaarrot Local CA/.test(body) || !/Fingerprint/i.test(body)) throw new Error(`details incomplete: ${body.slice(0, 200)}`)
    return { message: 'issuer Kaarrot Local CA, dates, serial, fingerprint' }
  })

  await step('SSL', 'ssl.renew', 'Renew one certificate, then Renew all', async () => {
    await press(inRow(`${base}.test`, (b) => b.innerText.trim() === 'Renew'), `Renew on ${base}.test`)
    const one = await toastLike(/Renewed|Couldn't renew/, 30000)
    await sleep(1000)
    await press(buttonByText(MAIN, (t) => t === 'Renew all'), 'Renew all')
    const all = await toastLike(/Renewed \d+ certificates|Renewed the certificate|Renewed \d+ of|Couldn't renew/, 60000)
    if (!one || !/^Renewed/.test(one)) throw new Error(`Renew: ${one || 'no result'}`)
    if (!all || !/^Renewed/.test(all) || / of /.test(all)) throw new Error(`Renew all: ${all || 'no result'}`)
    return { message: `${one} / ${all}` }
  })
}

if (want('mail')) {
  const send = async (subject) => {
    siteFile(base, 'fm-mail.php', `<?php $ok = mail('dev@example.test', $_GET['s'] ?? 'x', '<p>Hello from <b>Kaarrot</b></p>',
      "MIME-Version: 1.0\\r\\nContent-type: text/html; charset=utf-8\\r\\nFrom: fresh@kaarrot.test"); echo $ok ? 'sent' : 'failed';`)
    return get(`http://${base}.test/fm-mail.php?s=${encodeURIComponent(subject)}`)
  }
  const subject = `Fresh machine ${Date.now()}`
  await step('Mail', 'mail.catch', 'A mail sent by PHP is caught and listed', async (e) => {
    let r = await send(subject)
    for (let i = 0; i < 10 && r.status === 0; i++) { await sleep(1000); r = await send(subject) }
    if (r.body.trim() !== 'sent') throw new Error(`PHP mail(): ${r.status} ${r.body.slice(0, 160)}`)
    await navTo('Mail')
    const listed = await until(`document.querySelector('main')?.innerText.includes(${JSON.stringify(subject)})`, 20000)
    e.shots.push(await shot('mail-inbox'))
    if (!listed) throw new Error('the mail did not appear in the inbox')
    return { message: `"${subject}" caught` }
  })

  await step('Mail', 'mail.views', 'Open it: HTML, plain text, raw source and headers', async (e) => {
    need('mail.catch')
    await press(`() => [...document.querySelectorAll('main button')].find(b => b.innerText.includes(${JSON.stringify(subject)}))`, 'the mail row')
    const seen = []
    for (const tab of ['HTML', 'Plain text', 'Raw source', 'Headers']) {
      await press(`() => [...document.querySelectorAll('main [role=tab]')].find(t => t.innerText.trim() === ${JSON.stringify(tab)})`, `${tab} tab`)
      await sleep(600)
      const ok = tab === 'HTML'
        ? await evaluate(`!!document.querySelector('main iframe[title="Email HTML preview"]')`)
        : await evaluate(`[...document.querySelectorAll('main pre')].some(p => p.innerText.trim().length > 0)`)
      if (ok) seen.push(tab)
    }
    e.shots.push(await shot('mail-views'))
    if (seen.length < 4) throw new Error(`rendered only: ${seen.join(', ')}`)
    return { message: seen.join(', ') }
  })

  await step('Mail', 'mail.delete', 'Delete one email, then Clear all', async () => {
    need('mail.catch')
    await press(`() => document.querySelector('main button[aria-label="Delete email"]')`, 'Delete email')
    const gone = await until(`!document.querySelector('main')?.innerText.includes(${JSON.stringify(subject)})`, 10000)
    await send(`${subject} b`)
    await send(`${subject} c`)
    await until(`document.querySelector('main')?.innerText.includes(${JSON.stringify(`${subject} c`)})`, 20000)
    await press(buttonByText(MAIN, (t) => t === 'Clear all'), 'Clear all')
    await confirm('Clear all')
    const empty = await until(`/Inbox is empty/.test(document.querySelector('main')?.innerText || '')`, 10000)
    if (!gone) throw new Error('Delete email left the mail in the list')
    if (!empty) throw new Error('Clear all did not empty the inbox')
    return { message: 'deleted one; cleared two' }
  })
}

if (want('debug')) {
  await step('Debug', 'debug.capture', 'Live capture: a dump and a notice from a page show up', async (e) => {
    await navTo('Debug')
    const sw = `() => document.querySelector('main [role=switch][aria-label="Toggle live request capture"]')`
    if (!(await until(`!!(${sw})() && !(${sw})().disabled`, 15000))) throw new Error('no capture switch')
    if ((await evaluate(`(${sw})().getAttribute('aria-checked')`)) !== 'true') {
      await press(sw, 'capture switch')
      await until(`(${sw})()?.getAttribute('aria-checked') === 'true' && !(${sw})().disabled`, 30000)
    }
    await sleep(1500)
    siteFile(base, 'fm-dump.php', `<?php kaarrot_dump(['fresh' => 'dump-ok']); trigger_error('fresh notice', E_USER_NOTICE); echo 'ok';`)
    const r = await get(`http://${base}.test/fm-dump.php`)
    const shown = await until(`/dump-ok/.test(document.querySelector('main')?.innerText || '') && /fresh notice/.test(document.querySelector('main')?.innerText || '')`, 15000)
    e.shots.push(await shot('debug-feed'))
    if (!shown) throw new Error(`the dump or the notice did not appear (page: ${r.status} ${r.body.slice(0, 120)})`)
    return { message: 'dump and notice captured' }
  })

  await step('Debug', 'debug.clear', 'Clear the feed', async () => {
    need('debug.capture')
    await press(buttonByText(MAIN, (t) => t === 'Clear'), 'Clear')
    const empty = await until(`/Nothing captured yet/.test(document.querySelector('main')?.innerText || '')`, 8000)
    if (!empty) throw new Error('the feed was not cleared')
    return { message: 'cleared' }
  })

  await step('Debug', 'debug.xdebug', 'Turn Xdebug on (loads in the project\'s PHP), then off', async (e) => {
    await navTo('Debug')
    await press(buttonByText(MAIN, (t) => t === 'Turn on Xdebug'), 'Turn on Xdebug')
    const on = await until(`[...document.querySelectorAll('main button')].some(b => b.innerText.trim() === 'Turn off Xdebug')`, 300000, 2000)
    const notes = await toasts()
    await sleep(2000)
    const p = await probe('?ext=xdebug')
    e.shots.push(await shot('xdebug-on'))
    if (on) {
      await press(buttonByText(MAIN, (t) => t === 'Turn off Xdebug'), 'Turn off Xdebug')
      await until(`[...document.querySelectorAll('main button')].some(b => b.innerText.trim() === 'Turn on Xdebug')`, 120000, 2000)
    }
    const off = await probe('?ext=xdebug')
    if (!on) throw new Error(`still not on after 5 minutes ${notes.join(' / ')}`)
    if (!p.ext) throw new Error(`on, but PHP ${p.php} has not loaded xdebug ${notes.join(' / ')}`)
    if (off.ext) throw new Error('off, but PHP still loads xdebug')
    return { message: `loaded in PHP ${p.php}, then unloaded` }
  })
}

if (want('watcher')) {
  const name = 'fmwatch'
  await step('Watcher', 'watcher.create', 'Watch the projects folder: a new folder becomes a site', async (e) => {
    await navTo('Watcher')
    await typeInto(`() => document.querySelector('main #watched-folder')`, root, 'watched folder')
    await key('Tab', 'Tab', 9)
    await sleep(800)
    const sw = `() => document.querySelector('main [role=switch][aria-label="Watch for new project folders"]')`
    if ((await evaluate(`(${sw})()?.getAttribute('aria-checked')`)) !== 'true') await press(sw, 'Watch switch')
    await until(`/watching for new project folders/.test(document.querySelector('main')?.innerText || '')`, 8000)
    e.shots.push(await shot('watcher-on'))
    mkdirSync(join(root, name), { recursive: true })
    writeFileSync(join(root, name, 'index.php'), `<?php echo 'watched-ok';`)
    let page = { status: 0 }
    const end = Date.now() + 90000
    while (Date.now() < end) {
      await sleep(3000)
      page = await get(`http://${name}.test/`)
      if (page.status === 200) break
    }
    await navTo('Projects')
    const listed = await until(`document.querySelector('main')?.innerText.includes(${JSON.stringify(name)})`, 5000)
    e.shots.push(await shot('watcher-project'))
    if (!listed) throw new Error(`no ${name} project after 90 s`)
    if (page.status !== 200 || !/watched-ok/.test(page.body)) throw new Error(`listed, but http://${name}.test/ answered ${page.status || page.error}`)
    result.projects.push({ name, domain: `${name}.test`, template: 'watcher', ssl: false, marker: 'watched-ok' })
    return { message: `${name}.test created by the watcher and serving` }
  })

  await step('Watcher', 'watcher.off', 'Stop watching', async () => {
    await navTo('Watcher')
    const sw = `() => document.querySelector('main [role=switch][aria-label="Watch for new project folders"]')`
    if ((await evaluate(`(${sw})()?.getAttribute('aria-checked')`)) === 'true') await press(sw, 'Watch switch')
    if (!(await until(`/not watching/.test(document.querySelector('main')?.innerText || '')`, 8000))) throw new Error('still watching')
    return { message: 'not watching' }
  })
}

if (want('tooling')) {
  await step('Tooling', 'tooling.screen', 'Tooling screen', async (e) => {
    await navTo('Tooling')
    e.shots.push(await shot('tooling'))
    const text = await mainText()
    const notes = []
    if (/isn't available yet/.test(text)) notes.push('the project command runner is not built yet')
    notes.push('public sharing not exercised (it would put a site on the internet)')
    throw new Skip(notes.join('; '))
  })
}

if (want('logs')) {
  await step('Logs', 'logs.view', 'Logs: filter by source and level, pause, clear', async (e) => {
    await navTo('Logs')
    await sleep(1000)
    const chips = await evaluate(`[...document.querySelectorAll('main [role=group][aria-label="Log sources"] button')].map(b => b.innerText.trim())`)
    if (chips.length) {
      await press(`() => document.querySelector('main [role=group][aria-label="Log sources"] button')`, 'a source chip')
      const pressed = await evaluate(`document.querySelector('main [role=group][aria-label="Log sources"] button').getAttribute('aria-pressed')`)
      await press(`() => document.querySelector('main [role=group][aria-label="Log sources"] button')`, 'a source chip')
      if (pressed === null) throw new Error('source chips do not report their state')
    }
    await press(`() => [...document.querySelectorAll('main [role=group][aria-label="Minimum log level"] button')].find(b => b.innerText.trim() === 'WARN')`, 'WARN level')
    const warnOn = await evaluate(`[...document.querySelectorAll('main [role=group][aria-label="Minimum log level"] button')].find(b => b.innerText.trim() === 'WARN')?.getAttribute('aria-pressed')`)
    await press(`() => [...document.querySelectorAll('main [role=group][aria-label="Minimum log level"] button')].find(b => b.innerText.trim() === 'DEBUG')`, 'DEBUG level')
    await press(buttonByText(MAIN, (t) => t === 'Pause'), 'Pause')
    const paused = await until(`[...document.querySelectorAll('main button')].some(b => b.innerText.trim() === 'Resume')`, 3000)
    await press(buttonByText(MAIN, (t) => t === 'Resume'), 'Resume')
    await press(buttonByText(MAIN, (t) => t === 'Clear'), 'Clear')
    e.shots.push(await shot('logs'))
    if (warnOn !== 'true') throw new Error('the WARN level did not select')
    if (!paused) throw new Error('Pause did not switch to Resume')
    return { message: `${chips.length} sources (${chips.join(', ')}); level, pause, clear work` }
  })
}

if (want('doctor')) {
  await step('Doctor', 'doctor.run', 'Run the health checks after setup', async (e) => {
    await navTo('Doctor')
    await press(buttonByText(MAIN, (t) => t === 'Run checks'), 'Run checks')
    await sleep(1000)
    await until(`![...document.querySelectorAll('main button')].some(b => b.innerText.trim() === 'Checking…')`, 60000)
    const text = await mainText()
    e.shots.push(await shot('doctor'))
    if (/All checks passed/i.test(text)) return { message: 'All checks passed' }
    const fixing = text.match(/Needs fixing([\s\S]*?)(Worth a look|Also worth knowing|$)/i)
    if (fixing) throw new Error(`Needs fixing: ${fixing[1].replace(/\s+/g, ' ').trim().slice(0, 300)}`)
    throw new Warn(text.replace(/\s+/g, ' ').slice(0, 300))
  })
}

if (want('settings')) {
  await step('Settings', 'settings.theme', 'Light theme switch', async () => {
    await navTo('Settings')
    const sw = `() => document.querySelector('main [role=switch][aria-label="Light theme"]')`
    const before = await evaluate(`document.documentElement.classList.contains('dark')`)
    await press(sw, 'Light theme switch')
    await sleep(400)
    const after = await evaluate(`document.documentElement.classList.contains('dark')`)
    await press(sw, 'Light theme switch')
    if (after === before) throw new Error('the switch did not change the theme')
    return { message: 'switches the theme' }
  })

  await step('Settings', 'settings.placeholders', 'Start on boot, Notifications, Crash guard', async () => {
    const disabled = await evaluate(`['Start on system boot', 'Notifications', 'Crash guard'].map(l => {
      const s = document.querySelector('main [role=switch][aria-label="' + l + '"]'); return l + ':' + (s ? (s.disabled || s.getAttribute('aria-disabled') === 'true' ? 'disabled' : 'live') : 'missing') })`)
    throw new Skip(`not built yet, shown disabled: ${disabled.join(', ')}`)
  })

  await step('Settings', 'settings.updates', 'Check for updates', async () => {
    await press(buttonByText(MAIN, (t) => t === 'Check now'), 'Check now')
    await until(`![...document.querySelectorAll('main button')].some(b => b.innerText.trim() === 'Checking…')`, 60000)
    const text = await mainText()
    const line = (text.match(/You're up to date\.|Kaarrot [\d.]+ is available\.|Couldn't reach the update server[^\n]*|The check failed:[^\n]*/) || [''])[0]
    if (!line) throw new Error('no result shown')
    if (/Couldn't reach|failed/.test(line)) throw new Warn(line)
    return { message: line }
  })

  await step('Settings', 'settings.binaries', 'Installed binaries listed; remove one (Node 22)', async (e) => {
    await navTo('Settings')
    const text = await mainText()
    const listed = ['apache', 'nginx', 'mysql', 'php-8.4'].filter((n) => text.includes(n))
    const target = 'node-22'
    if (!text.includes(target)) throw new Skip(`${target} is not installed; listed: ${listed.join(', ')}`)
    await press(`() => [...document.querySelectorAll('main .font-mono')].find(el => el.innerText.trim().startsWith(${JSON.stringify(target + ' ')}))
      ?.parentElement?.querySelector('button')`, `Remove on ${target}`)
    await confirm('Remove')
    const t = await toastLike(/Removed|in use|can't|couldn't/i, 60000)
    await sleep(1000)
    e.shots.push(await shot('binary-removed'))
    const still = (await mainText()).includes(target)
    if (!t || !/^Removed/.test(t) || still) throw new Error(`${t || 'no result'}${still ? '; still listed' : ''}`)
    return { message: `${listed.length} core binaries listed; ${t}` }
  })
}

if (want('quit')) {
  await step('Shell', 'shell.quit-and-stop', 'Tray > Quit and stop services', async () => {
    await press(`() => document.querySelector('button[title="System tray"]')`, 'System tray button')
    await until(`/Quit and stop services/.test(document.body.innerText)`, 3000)
    await k.clickWhere(`() => [...document.querySelectorAll('button')].find(b => b.innerText.trim() === 'Quit and stop services')`)
    return { message: 'clicked; the suite checks that everything stopped' }
  }).catch(() => {})
}

k.save()
const counts = result.steps.reduce((a, s) => ((a[s.status] = (a[s.status] || 0) + 1), a), {})
console.log(`features done: ${JSON.stringify(counts)}`)
try { k.close() } catch { /* nothing to do */ }
process.exit(0)
