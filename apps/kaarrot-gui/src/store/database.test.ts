import { afterEach, describe, expect, it, vi } from 'vitest'
import { clearMocks, mockIPC } from '@tauri-apps/api/mocks'
import { emit } from '@tauri-apps/api/event'

async function freshStore() {
  vi.resetModules()
  return (await import('./database')).useDatabase
}

const tick = (ms = 20) => new Promise((r) => setTimeout(r, ms))

afterEach(() => clearMocks())

describe('database store — backup settings (B31)', () => {
  it('loads the saved folder and count, and saves them back through the daemon', async () => {
    const saved: Record<string, string> = { backup_folder: 'D:/backups', backup_keep: '30' }
    mockIPC((cmd, args) => {
      const a = (args ?? {}) as { key?: string; value?: string }
      if (cmd === 'get_setting') return saved[a.key ?? ''] ?? null
      if (cmd === 'set_setting') {
        saved[a.key ?? ''] = a.value ?? ''
        return null
      }
      if (cmd === 'db_list' || cmd === 'list_external_clients') return []
      return null
    })
    const useDatabase = await freshStore()

    await useDatabase.getState().hydrate()
    await tick()
    expect(useDatabase.getState().backupFolder).toBe('D:/backups')
    expect(useDatabase.getState().backupKeep).toBe(30)

    useDatabase.getState().setBackupFolder('  E:/elsewhere  ')
    useDatabase.getState().setBackupKeep(12)
    await useDatabase.getState().commitBackupSettings()
    expect(saved).toEqual({ backup_folder: 'E:/elsewhere', backup_keep: '12' })
  })

  it('ignores a saved count it cannot use', async () => {
    mockIPC((cmd, args) => {
      const a = (args ?? {}) as { key?: string }
      if (cmd === 'get_setting') return a.key === 'backup_keep' ? 'lots' : null
      if (cmd === 'db_list' || cmd === 'list_external_clients') return []
      return null
    })
    const useDatabase = await freshStore()
    await useDatabase.getState().hydrate()
    await tick()
    expect(useDatabase.getState().backupKeep).toBe(7)
  })
})

describe('database store — the list follows MySQL starting', () => {
  it('reloads by itself when MySQL starts after a failed load', async () => {
    let mysqlUp = false
    mockIPC(
      (cmd) => {
        if (cmd === 'db_list') {
          if (!mysqlUp) throw new Error("MySQL isn't running")
          return ['shop']
        }
        if (cmd === 'list_external_clients') return []
        return null
      },
      { shouldMockEvents: true },
    )
    const useDatabase = await freshStore()
    await useDatabase.getState().hydrate()
    await tick()
    expect(useDatabase.getState().error).toContain("isn't running")

    mysqlUp = true
    await emit('service:started', { name: 'mysql', display_name: 'MySQL', running: true })
    await tick(50)
    expect(useDatabase.getState().error).toBeNull()
    expect(useDatabase.getState().databases.map((d) => d.name)).toEqual(['shop'])
  })

  it('ignores other services starting', async () => {
    let calls = 0
    mockIPC(
      (cmd) => {
        if (cmd === 'db_list') {
          calls += 1
          throw new Error("MySQL isn't running")
        }
        if (cmd === 'list_external_clients') return []
        return null
      },
      { shouldMockEvents: true },
    )
    const useDatabase = await freshStore()
    await useDatabase.getState().hydrate()
    await tick()
    await emit('service:started', { name: 'apache', display_name: 'Apache', running: true })
    await tick(50)
    expect(calls).toBe(1)
  })
})

describe('database store — the list follows the daemon (bug 2)', () => {
  it('shows a database a project just created, and drops one that was dropped', async () => {
    mockIPC(
      (cmd) => {
        if (cmd === 'db_list') return ['shop']
        if (cmd === 'list_external_clients') return []
        return null
      },
      { shouldMockEvents: true },
    )
    const useDatabase = await freshStore()
    await useDatabase.getState().hydrate()
    await tick()
    expect(useDatabase.getState().databases.map((d) => d.name)).toEqual(['shop'])

    await emit('database:created', { name: 'xxg8q4hp_redislara' })
    await emit('database:created', { name: 'xxg8q4hp_redislara' })
    await tick()
    expect(useDatabase.getState().databases.map((d) => d.name)).toEqual([
      'shop',
      'xxg8q4hp_redislara',
    ])

    await emit('database:dropped', { name: 'shop' })
    await tick()
    expect(useDatabase.getState().databases.map((d) => d.name)).toEqual(['xxg8q4hp_redislara'])
  })

  it('applies a database created while the first list was still loading', async () => {
    let release: (() => void) | undefined
    mockIPC(
      async (cmd) => {
        if (cmd === 'db_list') {
          if (!release) await new Promise<void>((r) => (release = r))
          return ['shop']
        }
        if (cmd === 'list_external_clients') return []
        return null
      },
      { shouldMockEvents: true },
    )
    const useDatabase = await freshStore()
    const loading = useDatabase.getState().hydrate()
    await tick()
    await emit('database:created', { name: 'late_arrival' })
    release?.()
    await loading
    await tick()
    expect(useDatabase.getState().databases.map((d) => d.name)).toEqual(['shop', 'late_arrival'])
  })
})

describe('database store — one server at a time', () => {
  it('reads, creates and drops on the picked server', async () => {
    const calls: { cmd: string; args: Record<string, unknown> }[] = []
    mockIPC((cmd, args) => {
      const a = (args ?? {}) as Record<string, unknown>
      calls.push({ cmd, args: a })
      if (cmd === 'db_list') return a.engine === 'postgres' ? ['pg_shop'] : ['shop']
      if (cmd === 'list_external_clients') return []
      return null
    })
    const useDatabase = await freshStore()
    await useDatabase.getState().hydrate()
    expect(useDatabase.getState().engine).toBe('mysql')
    expect(calls.find((c) => c.cmd === 'db_list')?.args.engine).toBe('mysql')

    await useDatabase.getState().setEngine('postgres')
    expect(useDatabase.getState().databases.map((d) => d.name)).toEqual(['pg_shop'])

    useDatabase.getState().setNewName('blog')
    await useDatabase.getState().create()
    await useDatabase.getState().drop('pg_shop')
    expect(calls.find((c) => c.cmd === 'db_create')?.args).toMatchObject({
      name: 'blog',
      engine: 'postgres',
    })
    expect(calls.find((c) => c.cmd === 'db_drop')?.args).toMatchObject({
      name: 'pg_shop',
      engine: 'postgres',
    })
  })

  it("ignores another server's database events", async () => {
    mockIPC(
      (cmd) => {
        if (cmd === 'db_list') return ['shop']
        if (cmd === 'list_external_clients') return []
        return null
      },
      { shouldMockEvents: true },
    )
    const useDatabase = await freshStore()
    await useDatabase.getState().hydrate()
    await tick()

    await emit('database:created', { name: 'maria_only', engine: 'mariadb' })
    await emit('database:created', { name: 'legacy' })
    await tick()
    expect(useDatabase.getState().databases.map((d) => d.name)).toEqual(['shop', 'legacy'])
  })

  it('drops a list that arrives after the server was switched', async () => {
    let release: (v: string[]) => void = () => {}
    mockIPC((cmd, args) => {
      const a = (args ?? {}) as { engine?: string }
      if (cmd === 'db_list') {
        if (a.engine === 'mysql') return new Promise<string[]>((r) => (release = r))
        return ['maria_shop']
      }
      if (cmd === 'list_external_clients') return []
      return null
    })
    const useDatabase = await freshStore()
    const first = useDatabase.getState().hydrate()
    await tick()
    await useDatabase.getState().setEngine('mariadb')
    release(['stale_mysql'])
    await first
    expect(useDatabase.getState().engine).toBe('mariadb')
    expect(useDatabase.getState().databases.map((d) => d.name)).toEqual(['maria_shop'])
  })

  it('opens phpMyAdmin at the MariaDB server, and refuses for PostgreSQL', async () => {
    const opened: string[] = []
    mockIPC((cmd, args) => {
      if (cmd === 'open_url') opened.push((args as { url: string }).url)
      if (cmd === 'db_list' || cmd === 'list_external_clients') return []
      return null
    })
    const useDatabase = await freshStore()
    const { useServices } = await import('./services')
    useServices.setState({
      services: [
        {
          id: 'apache',
          name: 'Apache',
          port: 80,
          status: 'running',
          cpu: 0,
          mem: 0,
          uptime: 0,
          auto: false,
          installed: true,
        },
      ],
    })
    await useDatabase.getState().setEngine('mariadb')
    await useDatabase.getState().openPhpMyAdmin()
    expect(opened).toEqual(['http://localhost/phpmyadmin/?server=2'])

    await useDatabase.getState().setEngine('postgres')
    await expect(useDatabase.getState().openPhpMyAdmin()).rejects.toThrow(/MySQL and MariaDB/)
  })
})

describe('database store — external clients', () => {
  it('launches a client on the selected server', async () => {
    const launches: unknown[] = []
    mockIPC((cmd, args) => {
      if (cmd === 'launch_external_client') {
        launches.push(args)
        return null
      }
      if (cmd === 'db_list' || cmd === 'list_external_clients') return []
      return null
    })
    const useDatabase = await freshStore()
    await useDatabase.getState().launchClient('heidisql')
    await useDatabase.getState().setEngine('postgres')
    await useDatabase.getState().launchClient('dbeaver')
    expect(launches).toEqual([
      { name: 'heidisql', engine: 'mysql' },
      { name: 'dbeaver', engine: 'postgres' },
    ])
  })

  it("rejects with the daemon's reason when a launch is refused", async () => {
    mockIPC((cmd) => {
      if (cmd === 'launch_external_client') throw 'TablePlus is not installed'
      return []
    })
    const useDatabase = await freshStore()
    await expect(useDatabase.getState().launchClient('tableplus')).rejects.toBe(
      'TablePlus is not installed',
    )
  })
})

describe('database store — the port each server really listens on', () => {
  const row = (id: string, port: number) => ({
    id,
    name: id,
    port,
    status: 'stopped' as const,
    cpu: 0,
    mem: 0,
    uptime: 0,
    auto: false,
    installed: true,
  })

  it('reads the Services row, which reports a port moved off a taken default', async () => {
    const { enginePort } = await import('./database')
    const rows = [row('mysql', 3306), row('mariadb', 3308), row('postgres', 5433)]
    expect(enginePort('postgres', rows)).toBe(5433)
    expect(enginePort('mariadb', rows)).toBe(3308)
    expect(enginePort('mysql', rows)).toBe(3306)
  })

  it('falls back to the default only while no row has reported one', async () => {
    const { enginePort } = await import('./database')
    expect(enginePort('postgres', [])).toBe(5432)
    expect(enginePort('mariadb', [row('mariadb', 0)])).toBe(3307)
  })
})
