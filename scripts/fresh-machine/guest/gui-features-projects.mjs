import { sleep, Skip, Warn, DIALOG, dialogTitle, MAIN, buttonByText } from './cdp.mjs'

const APPS = [
  { name: 'fmlaravel', template: 'Laravel', ready: /Laravel is ready/, marker: 'Laravel' },
  { name: 'fmwordpress', template: 'WordPress', ready: /WordPress is ready/, marker: 'WordPress' },
  { name: 'fmsymfony', template: 'Symfony', ready: /Symfony is ready/, marker: 'Symfony' },
  { name: 'fmcake', template: 'CakePHP', ready: /CakePHP is ready/, marker: 'CakePHP' },
  { name: 'fmdrupal', template: 'Drupal', ready: /Drupal is ready/, marker: 'Drupal' },
]

const DRAWER = `document.querySelector('[data-slot=sheet-content]')`

export async function projectsSection({ k, get, siteFile, base, rowOf, inRow, confirm }) {
  const { evaluate, shot, press, until, key, typeInto, toasts, toastLike, mainText, navTo, step, need, result } = k

  const choose = async (label, option) => {
    await press(`() => document.querySelector('[role=combobox][aria-label=${JSON.stringify(label)}]')`, `"${label}" select`)
    if (!(await until(`[...document.querySelectorAll('[role=option]')].filter(o => o.getBoundingClientRect().width > 0 && o.checkVisibility()).some(o => o.innerText.trim().startsWith(${JSON.stringify(option)}))`, 5000))) {
      const offered = await evaluate(`[...document.querySelectorAll('[role=option]')].filter(o => o.getBoundingClientRect().width > 0 && o.checkVisibility()).map(o => o.innerText.trim()).join(', ')`)
      await key('Escape', 'Escape', 27)
      throw new Error(`"${label}" offers no "${option}" (offered: ${offered})`)
    }
    await press(`() => [...document.querySelectorAll('[role=option]')].filter(o => o.getBoundingClientRect().width > 0 && o.checkVisibility()).find(o => o.innerText.trim().startsWith(${JSON.stringify(option)}))`, `option ${option}`)
    await sleep(500)
  }
  const openDrawer = async (name) => {
    await navTo('Projects')
    await press(inRow(name, (b) => b.title === 'Settings'), `Settings on ${name}`)
    if (!(await until(`!!${DRAWER}`, 5000))) throw new Error(`the settings drawer for ${name} did not open`)
    await sleep(500)
  }
  const saveDrawer = async (name) => {
    await press(`() => [...${DRAWER}.querySelectorAll('button')].find(b => b.innerText.trim() === 'Save changes' && !b.disabled)`, 'Save changes')
    const t = await toastLike(/^Saved |Couldn't save/, 90000)
    if (!t || !t.startsWith('Saved')) {
      const alert = await evaluate(`${DRAWER}?.querySelector('[role=alert]')?.innerText || ''`).catch(() => '')
      throw new Error(t || alert || `no result saving ${name}`)
    }
    return t
  }
  const php = async (name, file = 'fm-ver.php') => {
    siteFile(name, file, `<?php echo PHP_VERSION;`)
    return (await get(`http://${name}.test/${file}`)).body.trim()
  }

  for (const app of APPS) {
    await step('Projects', `project.new.${app.template.toLowerCase()}`, `New project: ${app.template}`, async (e) => {
      await navTo('Projects')
      await press(buttonByText(MAIN, (t) => /New project$/.test(t)), 'New project button')
      if (!(await until(`${dialogTitle} === 'New project'`, 5000))) throw new Error('the New project dialog did not open')
      await typeInto(`() => (${DIALOG}).querySelector('input[placeholder="my-app"]')`, app.name, 'Project name')
      await press(`() => [...(${DIALOG}).querySelectorAll('button')].find(b => b.querySelector('div')?.innerText.trim() === ${JSON.stringify(app.template)})`, `${app.template} template`)
      await sleep(400)
      const form = await evaluate(`(() => { const d = ${DIALOG}; const c = [...d.querySelectorAll('button')].find(b => b.innerText.trim() === 'Create project');
        return { php: d.querySelector('[aria-label="PHP version for the new project"]')?.innerText.trim(), canCreate: !!c && !c.disabled,
          alert: [...d.querySelectorAll('[role=alert]')].map(a => a.innerText.trim()).join(' ') } })()`)
      e.shots.push(await shot(`new-${app.name}`))
      if (!form.canCreate) throw new Error(`Create project is disabled ${form.alert}`)
      const stale = await toasts()
      await press(buttonByText(DIALOG, (t) => t === 'Create project'), 'Create project')
      const t0 = Date.now()
      const end = await until(`(() => {
          // Each old toast hides one toast with its text, so the same failure
          // twice in a row still counts as this project's result.
          const stale = ${JSON.stringify(stale)};
          const fresh = (t) => { const i = stale.indexOf(t); if (i < 0) return true; stale.splice(i, 1); return false };
          const toast = [...document.querySelectorAll('[data-sonner-toast]')].map(t => t.innerText.replace(/\\s+/g, ' ').trim())
            .filter(fresh).find(t => /is ready|^Created |already exists|is not running|Failed|failed|couldn't|requires PHP/i.test(t));
          const title = ${dialogTitle};
          if (title && title.startsWith('Created')) return 'outcome:' + title;
          if (toast && (!title || title === 'New project')) return 'toast:' + toast;
          return null })()`, 20 * 60 * 1000, 2000)
      const seconds = Math.round((Date.now() - t0) / 1000)
      e.shots.push(await shot(`created-${app.name}`))
      if (!end) throw new Error(`no result after 20 minutes; progress: ${await evaluate(`(${DIALOG})?.innerText.replace(/\\s+/g, ' ').slice(0, 200) || ''`)}`)
      let warning = null
      if (end.startsWith('outcome:')) {
        const detail = await evaluate(`(${DIALOG}).innerText.replace(/\\s+/g, ' ').slice(0, 500)`)
        await press(buttonByText(DIALOG, (t) => t === 'Done'), 'Done')
        if (end.includes('with warnings')) warning = detail
      } else if (!app.ready.test(end) && !/Created /.test(end)) {
        await k.closeDialogs()
        throw new Error(`${end.slice(6)} (after ${seconds} s, PHP ${form.php})`)
      }
      result.projects.push({ name: app.name, domain: `${app.name}.test`, template: app.template, ssl: true, marker: app.marker })
      await navTo('Projects')
      if (!(await until(`document.querySelector('main')?.innerText.includes(${JSON.stringify(app.name)})`, 5000))) throw new Error('created, but not in the project list')
      if (warning) throw new Warn(`created in ${seconds} s with warnings: ${warning}`)
      return { message: `${end.slice(end.indexOf(':') + 1).slice(0, 160)} (${seconds} s, PHP ${form.php})` }
    })
  }

  await step('Projects', 'project.search', 'Search the project list', async () => {
    await navTo('Projects')
    await typeInto(`() => document.querySelector('main input[placeholder="Search projects…"]')`, base, 'search box')
    await sleep(500)
    const text = await mainText()
    const others = result.projects.map((p) => p.name).filter((n) => n !== base && text.includes(n))
    await typeInto(`() => document.querySelector('main input[placeholder="Search projects…"]')`, '', 'search box')
    if (!text.includes(base)) throw new Error(`searching "${base}" hid it`)
    if (others.length) throw new Error(`searching "${base}" still shows ${others.join(', ')}`)
    return { message: `"${base}" shows only ${base}` }
  })

  await step('Projects', 'project.php', 'Switch a project\'s PHP from its row; the site follows', async (e) => {
    await navTo('Projects')
    const before = await php(base)
    const target = before.startsWith('8.3') ? '8.4' : '8.3'
    await choose(`PHP version for ${base}`, target)
    await sleep(3000)
    const after = await php(base)
    e.shots.push(await shot('project-php'))
    const back = before.split('.').slice(0, 2).join('.')
    await choose(`PHP version for ${base}`, back).catch(() => {})
    await sleep(2000)
    if (!after.startsWith(target)) throw new Error(`set ${target}, the site still runs ${after} ${(await toasts()).join(' / ')}`)
    return { message: `${before} -> ${after} -> ${await php(base)}` }
  })

  await step('Projects', 'project.ssl', 'Turn a project\'s HTTPS off and on in its settings', async () => {
    await openDrawer(base)
    const sw = `() => ${DRAWER}.querySelector('[role=switch][aria-label="Serve this project over HTTPS"]')`
    const was = await evaluate(`(${sw})()?.getAttribute('aria-checked')`)
    if (was !== 'true') throw new Error(`HTTPS shows ${was} for ${base}`)
    await press(sw, 'HTTPS switch')
    const t1 = await saveDrawer(base)
    await sleep(1500)
    const listedOff = await evaluate(`(${rowOf(base)})?.innerText || ''`)
    await openDrawer(base)
    await press(sw, 'HTTPS switch')
    const t2 = await saveDrawer(base)
    await sleep(1500)
    const listedOn = await evaluate(`(${rowOf(base)})?.innerText || ''`)
    if (!/no SSL|http:\/\//.test(listedOff)) throw new Error(`after turning HTTPS off the row reads: ${listedOff.replace(/\s+/g, ' ')}`)
    if (!/https:\/\//.test(listedOn)) throw new Error(`after turning it back on the row reads: ${listedOn.replace(/\s+/g, ' ')}`)
    return { message: `${t1} (off) / ${t2} (on)` }
  })

  await step('Projects', 'project.domain', 'Add an extra domain; it serves the site; remove it', async (e) => {
    await openDrawer(base)
    await typeInto(`() => ${DRAWER}.querySelector('input[aria-label="Add a domain"]')`, `www.${base}`, 'Add a domain')
    await key('Enter', 'Enter', 13)
    await sleep(500)
    const added = await evaluate(`${DRAWER}.innerText.includes('www.${base}.test')`)
    if (!added) throw new Error(`www.${base}.test was not added to the list: ${await evaluate(`${DRAWER}.querySelector('[role=alert]')?.innerText || ''`)}`)
    const t = await saveDrawer(base)
    await sleep(2000)
    const page = await get(`http://www.${base}.test/fm-ver.php`)
    e.shots.push(await shot('project-domain'))
    await openDrawer(base)
    await press(`() => ${DRAWER}.querySelector('button[aria-label="Remove www.${base}.test"]')`, 'Remove domain')
    await saveDrawer(base).catch(() => {})
    if (page.status !== 200) throw new Error(`saved (${t}), but http://www.${base}.test/ answered ${page.status || page.error}`)
    return { message: `www.${base}.test served PHP ${page.body.trim()}; removed again` }
  })

  const laravel = 'fmlaravel'
  await step('Projects', 'project.node', 'Pin a project to a Node version, then back to Global', async () => {
    need('project.new.laravel')
    await openDrawer(laravel)
    const label = `Node version for ${laravel}`
    await press(`() => document.querySelector('[role=combobox][aria-label=${JSON.stringify(label)}]')`, 'Node select')
    const VISIBLE_OPTIONS = `[...document.querySelectorAll('[role=option]')].filter(o => o.getBoundingClientRect().width > 0 && o.checkVisibility())`
    const offered = (await until(`(() => { const o = ${VISIBLE_OPTIONS}.map(o => o.innerText.trim()); return o.length ? o : null })()`, 4000)) || []
    const version = offered.find((o) => /^\d/.test(o))
    if (!version) {
      await key('Escape', 'Escape', 27)
      throw new Skip(`no Node version to pin (offered: ${offered.join(', ')})`)
    }
    await press(`() => ${VISIBLE_OPTIONS}.find(o => o.innerText.trim() === ${JSON.stringify(version)})`, `option ${version}`)
    await sleep(500)
    if (!(await evaluate(`!!${DRAWER}`))) throw new Error(`picking Node ${version} in the select closed the settings drawer`)
    const t1 = await saveDrawer(laravel)
    await openDrawer(laravel)
    await choose(label, 'Global')
    const t2 = await saveDrawer(laravel)
    return { message: `${version}: ${t1}; back to Global: ${t2}` }
  })

  await step('Projects', 'project.workers', 'Laravel: keep the queue worker running, see it run, turn it off', async (e) => {
    need('project.new.laravel')
    await openDrawer(laravel)
    const sw = `() => ${DRAWER}.querySelector('[role=switch][aria-label="Keep the queue worker of ${laravel} running"]')`
    if (!(await until(`!!(${sw})()`, 10000))) throw new Error('no queue worker switch in the drawer')
    await press(sw, 'queue worker switch')
    const running = await until(`[...${DRAWER}.querySelectorAll('[role=status]')].some(s => s.innerText.trim() === 'running')`, 60000, 1000)
    await press(`() => ${DRAWER}.querySelector('button[aria-label="Show the queue worker log"]')`, 'queue worker log').catch(() => {})
    await sleep(3000)
    e.shots.push(await shot('laravel-worker'))
    const states = await evaluate(`[...${DRAWER}.querySelectorAll('[role=status]')].map(s => s.innerText.trim()).join(', ')`)
    await press(sw, 'queue worker switch')
    const stopped = await until(`![...${DRAWER}.querySelectorAll('[role=status]')].some(s => s.innerText.trim() === 'running')`, 60000, 1000)
    if (!running) throw new Error(`the queue worker did not reach "running" (states: ${states}) ${(await toasts()).join(' / ')}`)
    if (!stopped) throw new Error('turning it off left it running')
    return { message: `ran, then stopped (states seen: ${states})` }
  })

  await step('Projects', 'project.rename', 'Rename a project; the new name serves it', async () => {
    need('project.new.cakephp')
    const from = 'fmcake'
    const to = 'fmcake2'
    await openDrawer(from)
    await typeInto(`() => ${DRAWER}.querySelector('input[aria-label="Site name"]')`, to, 'Site name')
    const t = await saveDrawer(from)
    await sleep(3000)
    const page = await get(`http://${to}.test/`)
    const old = await get(`http://${from}.test/`)
    const p = result.projects.find((x) => x.name === from)
    if (p) Object.assign(p, { name: to, domain: `${to}.test` })
    if (page.status === 0) throw new Error(`${t}, but http://${to}.test/ does not answer (${page.error})`)
    return { message: `${t}; ${to}.test answers ${page.status}; ${from}.test answers ${old.status || old.error}` }
  })

  await step('Projects', 'project.open', 'Open in browser and Show folder raise no error', async () => {
    await navTo('Projects')
    await press(inRow(base, (b) => b.title === 'Open in browser'), 'Open in browser')
    await sleep(2500)
    await press(inRow(base, (b) => b.title === 'Show project folder'), 'Show project folder')
    await sleep(2500)
    const errs = (await toasts()).filter((t) => /couldn't open/i.test(t))
    if (errs.length) throw new Error(errs.join(' / '))
    return { message: 'both opened without an error (the browser and Explorer windows are outside this check)' }
  })

  await step('Projects', 'project.delete', 'Delete a project (with confirmation)', async (e) => {
    need('project.new.symfony')
    const name = 'fmsymfony'
    await navTo('Projects')
    await press(inRow(name, (b) => b.title === 'Delete'), `Delete on ${name}`)
    const text = await evaluate(`(${DIALOG})?.innerText || ''`)
    await confirm('Delete')
    const t = await toastLike(/^Deleted |Couldn't delete/, 90000)
    await sleep(1500)
    e.shots.push(await shot('project-deleted'))
    const listed = (await mainText()).includes(name)
    const page = await get(`http://${name}.test/`)
    const p = result.projects.findIndex((x) => x.name === name)
    if (p >= 0) result.projects.splice(p, 1)
    if (!t || !t.startsWith('Deleted')) throw new Error(t || 'no result')
    if (listed) throw new Error(`${t}, but ${name} is still listed`)
    if (page.status === 200 && /Symfony/.test(page.body)) throw new Error(`${t}, but http://${name}.test/ still serves the app`)
    if (/, but:/.test(t)) throw new Warn(t)
    return { message: `${t}; confirmation said: "${text.replace(/\s+/g, ' ').slice(0, 140)}"; ${name}.test now answers ${page.status || page.error}` }
  })
}
