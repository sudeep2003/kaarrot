import { afterEach, describe, expect, it } from 'vitest'
import { clearMocks, mockIPC } from '@tauri-apps/api/mocks'
import { emit } from '@tauri-apps/api/event'
import { useProjects } from './projects'
import { toProject } from '@/lib/ipc'

const site = (id: string, domain: string) => ({
  id,
  name: domain.replace('.test', ''),
  domain,
  php_version: '8.4',
  root_path: `D:/sites/${id}`,
  ssl_enabled: false,
  public_dir: null,
  app_type: 'blank',
  created_database: null,
  setup_options: null,
  install_status: 'scaffolded',
  created_at: '',
  updated_at: '',
})

describe('a project record from the daemon', () => {
  it('carries the server its database is on', () => {
    const onPostgres = toProject({
      ...site('p1', 'shop.test'),
      created_database: 'ab_shop',
      created_database_engine: 'postgres',
    })
    expect([onPostgres.db, onPostgres.dbEngine]).toEqual(['ab_shop', 'postgres'])
  })

  it('reads a database from a daemon that predates the choice as MySQL', () => {
    const older = toProject({ ...site('p1', 'shop.test'), created_database: 'ab_shop' })
    expect(older.dbEngine).toBe('mysql')
  })

  it('names no server when there is no database', () => {
    const none = toProject({ ...site('p1', 'shop.test'), created_database_engine: null })
    expect([none.db, none.dbEngine]).toEqual([undefined, undefined])
  })
})

const tick = (ms = 10) => new Promise((r) => setTimeout(r, ms))

afterEach(() => {
  clearMocks()
  useProjects.setState({ hydrated: false, projects: [], error: null })
})

describe('projects store hydrate', () => {
  it('keeps a site created while the list was loading', async () => {
    let answerList: (v: unknown) => void = () => {}
    mockIPC(
      (cmd) => {
        if (cmd === 'get_projects') return new Promise((resolve) => (answerList = resolve))
        if (cmd === 'list_wordpress_login_capable') return []
        return null
      },
      { shouldMockEvents: true },
    )

    const hydrating = useProjects.getState().hydrate()
    await tick()
    await emit('project:created', site('p1', 'watched.test'))
    answerList([])
    await hydrating
    await tick()

    expect(useProjects.getState().projects.map((p) => p.url)).toEqual(['watched.test'])
  })

  it('does not double events after a failed load is retried', async () => {
    let calls = 0
    let capable = 0
    mockIPC(
      (cmd) => {
        if (cmd === 'get_projects') {
          calls += 1
          if (calls === 1) return Promise.reject(new Error('daemon not ready'))
          return []
        }
        if (cmd === 'list_wordpress_login_capable') {
          capable += 1
          return []
        }
        return null
      },
      { shouldMockEvents: true },
    )

    await useProjects.getState().hydrate()
    expect(useProjects.getState().error).toContain('daemon not ready')
    await useProjects.getState().hydrate()
    await tick()

    const before = capable
    await emit('project:created', site('p2', 'two.test'))
    await tick()
    expect(capable - before).toBe(1)
  })
})

describe('projects store — per-project Node', () => {
  it('reads the pin and sends it only when it changed', async () => {
    const inputs: Record<string, unknown>[] = []
    let row = { ...site('p1', 'shop.test'), node_version: null as string | null }
    mockIPC(
      (cmd, args) => {
        if (cmd === 'get_projects') return [row]
        if (cmd === 'list_wordpress_login_capable') return []
        if (cmd === 'update_project') {
          const input = (args as { input: Record<string, unknown> }).input
          inputs.push(input)
          if (typeof input.node_version === 'string') {
            row = { ...row, node_version: input.node_version === '' ? null : input.node_version }
          }
          return row
        }
        return null
      },
      { shouldMockEvents: true },
    )
    await useProjects.getState().hydrate()
    const p = useProjects.getState().projects[0]!
    expect(p.node).toBeUndefined()

    await useProjects.getState().update({ ...p, node: '22' })
    expect(inputs[0]?.node_version).toBe('22')
    expect(useProjects.getState().projects[0]?.node).toBe('22')

    await useProjects.getState().update({ ...useProjects.getState().projects[0]!, ssl: true })
    expect('node_version' in (inputs[1] ?? {})).toBe(false)

    await useProjects.getState().update({ ...useProjects.getState().projects[0]!, node: undefined })
    expect(inputs[2]?.node_version).toBe('')
    expect(useProjects.getState().projects[0]?.node).toBeUndefined()
  })
})

const rawWorker = (kind: string, over: Record<string, unknown> = {}) => ({
  project_id: 'p1',
  kind,
  enabled: false,
  extra_args: '',
  state: 'stopped',
  pid: null,
  uptime_secs: null,
  restarts: 0,
  last_error: null,
  command: `php artisan ${kind}`,
  blocked: null,
  ...over,
})
const rawList = (over: Record<string, Record<string, unknown>> = {}) =>
  ['queue', 'schedule', 'horizon'].map((k) => rawWorker(k, over[k]))

describe('projects store — background workers', () => {
  afterEach(() => {
    useProjects.setState({ workers: {}, workersError: {}, workerPending: [] })
  })

  it('loads a project’s workers, and keeps a failed read out of the list', async () => {
    let fail = true
    mockIPC((cmd) => {
      if (cmd === 'list_workers') {
        if (fail) return Promise.reject(new Error('not a Laravel project'))
        return rawList({ schedule: { enabled: true, state: 'running', uptime_secs: 42 } })
      }
      return null
    })
    await useProjects.getState().loadWorkers('p1')
    expect(useProjects.getState().workers.p1).toBeUndefined()
    expect(useProjects.getState().workersError.p1).toContain('not a Laravel project')

    fail = false
    await useProjects.getState().loadWorkers('p1')
    const list = useProjects.getState().workers.p1!
    expect(list.map((w) => w.kind)).toEqual(['queue', 'schedule', 'horizon'])
    expect(list[1]).toMatchObject({ enabled: true, state: 'running', uptimeSecs: 42 })
    expect(useProjects.getState().workersError.p1).toBeUndefined()
  })

  it('shows a switch-on at once, and Horizon taking the queue over', async () => {
    let answer: (v: unknown) => void = () => {}
    mockIPC((cmd, args) => {
      if (cmd === 'list_workers') return rawList({ queue: { enabled: true, state: 'running' } })
      if (cmd === 'set_worker_enabled') {
        expect(args).toMatchObject({ projectId: 'p1', kind: 'horizon', enabled: true })
        return new Promise((resolve) => (answer = resolve))
      }
      return null
    })
    await useProjects.getState().loadWorkers('p1')

    const switching = useProjects.getState().setWorkerEnabled('p1', 'horizon', true)
    let list = useProjects.getState().workers.p1!
    expect(list[2]).toMatchObject({ enabled: true, state: 'starting' })
    expect(list[0]).toMatchObject({ enabled: false, state: 'stopped' })
    expect(useProjects.getState().workerPending).toEqual(['p1:horizon'])

    await tick()
    answer(rawList({ horizon: { enabled: true, state: 'running', pid: 77 } }))
    await switching
    list = useProjects.getState().workers.p1!
    expect(list[2]).toMatchObject({ state: 'running', pid: 77 })
    expect(useProjects.getState().workerPending).toEqual([])
  })

  it('puts everything back when the daemon refuses, and says why', async () => {
    mockIPC((cmd) => {
      if (cmd === 'list_workers') return rawList({ queue: { enabled: true, state: 'running' } })
      if (cmd === 'set_worker_enabled')
        return Promise.reject(new Error('there is no vendor/ folder — run `composer install`'))
      if (cmd === 'set_worker_args') return Promise.reject(new Error('`|` is a shell operator'))
      if (cmd === 'stop_worker') return Promise.reject(new Error('daemon gone'))
      return null
    })
    await useProjects.getState().loadWorkers('p1')
    const before = useProjects.getState().workers.p1

    await expect(useProjects.getState().setWorkerEnabled('p1', 'horizon', true)).rejects.toThrow(
      'composer install',
    )
    expect(useProjects.getState().workers.p1).toEqual(before)

    await expect(useProjects.getState().setWorkerArgs('p1', 'queue', '--a | b')).rejects.toThrow(
      'shell operator',
    )
    expect(useProjects.getState().workers.p1![0]!.extraArgs).toBe('')

    await expect(useProjects.getState().workerAction('p1', 'queue', 'stop')).rejects.toThrow(
      'daemon gone',
    )
    expect(useProjects.getState().workers.p1![0]!.state).toBe('running')
    expect(useProjects.getState().workerPending).toEqual([])
  })

  it('stops optimistically and adopts the daemon’s record', async () => {
    mockIPC((cmd) => {
      if (cmd === 'list_workers') return rawList({ queue: { enabled: true, state: 'running', pid: 9 } })
      if (cmd === 'stop_worker') return rawWorker('queue', { enabled: true, state: 'stopped' })
      if (cmd === 'set_worker_args')
        return rawWorker('queue', {
          enabled: true,
          state: 'starting',
          extra_args: '--queue=emails',
          command: 'php artisan queue:work --queue=emails',
        })
      return null
    })
    await useProjects.getState().loadWorkers('p1')
    const stopping = useProjects.getState().workerAction('p1', 'queue', 'stop')
    expect(useProjects.getState().workers.p1![0]).toMatchObject({ state: 'stopped', pid: null })
    await stopping
    expect(useProjects.getState().workers.p1![0]!.enabled).toBe(true)

    await useProjects.getState().setWorkerArgs('p1', 'queue', '--queue=emails')
    expect(useProjects.getState().workers.p1![0]).toMatchObject({
      extraArgs: '--queue=emails',
      command: 'php artisan queue:work --queue=emails',
    })
  })

  it('follows worker:changed for a loaded list only, and forgets a deleted project', async () => {
    mockIPC(
      (cmd) => {
        if (cmd === 'get_projects') return [site('p1', 'shop.test')]
        if (cmd === 'list_wordpress_login_capable') return []
        if (cmd === 'list_workers') return rawList()
        return null
      },
      { shouldMockEvents: true },
    )
    await useProjects.getState().hydrate()
    await emit('worker:changed', rawWorker('queue', { project_id: 'p2', state: 'running' }))
    await tick()
    expect(useProjects.getState().workers.p2).toBeUndefined()

    await useProjects.getState().loadWorkers('p1')
    await emit('worker:changed', rawWorker('schedule', { state: 'backing_off', restarts: 3 }))
    await tick()
    expect(useProjects.getState().workers.p1![1]).toMatchObject({ state: 'backing_off', restarts: 3 })
    expect(useProjects.getState().workers.p1!).toHaveLength(3)

    await emit('project:deleted', { id: 'p1' })
    await tick()
    expect(useProjects.getState().workers.p1).toBeUndefined()
  })
})
