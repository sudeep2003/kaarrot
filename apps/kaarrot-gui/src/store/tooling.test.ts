import { afterEach, describe, expect, it, vi } from 'vitest'
import { clearMocks, mockIPC } from '@tauri-apps/api/mocks'
import { emit } from '@tauri-apps/api/event'

async function freshStore() {
  vi.resetModules()
  return (await import('./tooling')).useTooling
}

const tick = (ms = 30) => new Promise((r) => setTimeout(r, ms))

afterEach(() => clearMocks())

const tunnel = (url: string | null) => ({
  project_id: 'p1',
  domain: 'shop.test',
  provider: 'cloudflare',
  url,
  running: true,
  pid: 42,
  started_at: '2026-10-20T00:00:00Z',
})

const overview = (tunnels: unknown[] = [], token = false) => ({
  tunnels,
  cloudflared_installed: true,
  ngrok_installed: false,
  ngrok_token_saved: token,
})

describe('tooling store — tunnels', () => {
  it('starts a tunnel and keeps the URL the daemon reports', async () => {
    const calls: unknown[] = []
    mockIPC(
      (cmd, args) => {
        if (cmd === 'get_binaries') return []
        if (cmd === 'list_tunnels') return overview()
        if (cmd === 'start_tunnel') {
          calls.push(args)
          return tunnel('https://calm-river.trycloudflare.com')
        }
        return null
      },
      { shouldMockEvents: true },
    )
    const useTooling = await freshStore()
    await useTooling.getState().hydrate()
    const t = await useTooling.getState().startTunnel('p1', 'cloudflare')
    expect(calls).toEqual([{ projectId: 'p1', provider: 'cloudflare' }])
    expect(t.url).toBe('https://calm-river.trycloudflare.com')
    expect(useTooling.getState().tunnels.p1?.url).toBe('https://calm-river.trycloudflare.com')
    expect(useTooling.getState().tunnelPending).toEqual({})
  })

  it('keeps the refusal beside the project and rejects', async () => {
    mockIPC(
      (cmd) => {
        if (cmd === 'get_binaries') return []
        if (cmd === 'list_tunnels') return overview()
        if (cmd === 'start_tunnel') throw new Error('no web server is running')
        return null
      },
      { shouldMockEvents: true },
    )
    const useTooling = await freshStore()
    await useTooling.getState().hydrate()
    await expect(useTooling.getState().startTunnel('p1', 'cloudflare')).rejects.toThrow('no web server')
    expect(useTooling.getState().tunnelError.p1).toContain('no web server')
    expect(useTooling.getState().tunnels.p1).toBeUndefined()
  })

  it('follows tunnel:started and tunnel:stopped from other clients', async () => {
    mockIPC(
      (cmd) => {
        if (cmd === 'get_binaries') return []
        if (cmd === 'list_tunnels') return overview()
        return null
      },
      { shouldMockEvents: true },
    )
    const useTooling = await freshStore()
    await useTooling.getState().hydrate()
    await emit('tunnel:started', tunnel('https://x.trycloudflare.com'))
    await tick()
    expect(useTooling.getState().tunnels.p1?.url).toBe('https://x.trycloudflare.com')
    await emit('tunnel:stopped', { project_id: 'p1', reason: 'connection to the edge lost' })
    await tick()
    expect(useTooling.getState().tunnels.p1).toBeUndefined()
    expect(useTooling.getState().tunnelError.p1).toBe('connection to the edge lost')
  })

  it('stops optimistically and restores on a refusal', async () => {
    mockIPC(
      (cmd) => {
        if (cmd === 'get_binaries') return []
        if (cmd === 'list_tunnels') return overview([tunnel('https://x.trycloudflare.com')])
        if (cmd === 'stop_tunnel') throw new Error('access denied')
        return null
      },
      { shouldMockEvents: true },
    )
    const useTooling = await freshStore()
    await useTooling.getState().hydrate()
    await expect(useTooling.getState().stopTunnel('p1')).rejects.toThrow('access denied')
    expect(useTooling.getState().tunnels.p1?.url).toBe('https://x.trycloudflare.com')
  })

  it('reports only whether an ngrok token is saved', async () => {
    let saved = false
    mockIPC(
      (cmd) => {
        if (cmd === 'get_binaries') return []
        if (cmd === 'list_tunnels') return overview([], saved)
        if (cmd === 'set_ngrok_token') {
          saved = true
          return overview([], true)
        }
        return null
      },
      { shouldMockEvents: true },
    )
    const useTooling = await freshStore()
    await useTooling.getState().hydrate()
    expect(useTooling.getState().ngrokTokenSaved).toBe(false)
    await useTooling.getState().saveNgrokToken('2abc')
    expect(useTooling.getState().ngrokTokenSaved).toBe(true)
  })
})

describe('tooling store — readiness and partial failures', () => {
  it('keeps the binaries list when only the tunnels read fails', async () => {
    mockIPC(
      (cmd) => {
        if (cmd === 'get_binaries')
          return [{ name: 'php-8.4', version: '8.4.26', install_path: 'x', installed_at: 't' }]
        if (cmd === 'list_tunnels') throw new Error('unknown method')
        return null
      },
      { shouldMockEvents: true },
    )
    const useTooling = await freshStore()
    await useTooling.getState().hydrate()
    expect(useTooling.getState().binaries.map((b) => b.id)).toEqual(['php-8.4'])
    expect(useTooling.getState().error).toBeNull()
    expect(useTooling.getState().tunnelsError).toContain('unknown method')
  })

  it('follows tunnel:providers when the token is saved elsewhere', async () => {
    mockIPC(
      (cmd) => {
        if (cmd === 'get_binaries') return []
        if (cmd === 'list_tunnels') return overview()
        return null
      },
      { shouldMockEvents: true },
    )
    const useTooling = await freshStore()
    await useTooling.getState().hydrate()
    await emit('tunnel:providers', overview([], true))
    await tick()
    expect(useTooling.getState().ngrokTokenSaved).toBe(true)
  })
})
