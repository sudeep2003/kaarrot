import { afterEach, describe, expect, it, vi } from 'vitest'
import { clearMocks, mockIPC } from '@tauri-apps/api/mocks'

async function freshStore() {
  vi.resetModules()
  return (await import('./updates')).useUpdates
}

afterEach(() => clearMocks())

const status = (over: Record<string, unknown> = {}) => ({
  current: '0.1.0',
  latest_stable: '0.2.0',
  latest_edge: '0.3.0-rc.1',
  channel: 'stable',
  available: true,
  target: '0.2.0',
  ahead_of_stable: false,
  source: 'live',
  checked_at_epoch: 1_700_000_000,
  blocked_reason: null,
  ...over,
})

describe('updates store (E7)', () => {
  it('reads the cached answer first, without asking the release server', async () => {
    const calls: string[] = []
    mockIPC((cmd) => {
      calls.push(cmd)
      if (cmd === 'cached_update_status') return status({ source: 'cached' })
      return null
    })
    const useUpdates = await freshStore()

    await useUpdates.getState().hydrate()
    const s = useUpdates.getState()
    expect(calls).toEqual(['cached_update_status'])
    expect(s.status?.target).toBe('0.2.0')
    expect(s.status?.checkedAt).toBe(1_700_000_000_000)
    expect(s.unreachable).toBe(false)
  })

  it('says when a check could not reach the release server', async () => {
    mockIPC((cmd) => {
      if (cmd === 'check_update') return status({ source: 'cached', blocked_reason: 'no key' })
      return null
    })
    const useUpdates = await freshStore()

    await useUpdates.getState().checkNow()
    const s = useUpdates.getState()
    expect(s.unreachable).toBe(true)
    expect(s.checking).toBe(false)
    expect(s.status?.blockedReason).toBe('no key')
  })

  it('keeps the last answer when a check fails, and reports why', async () => {
    let fail = false
    mockIPC((cmd) => {
      if (fail) throw new Error('daemon unreachable')
      if (cmd === 'cached_update_status') return status()
      if (cmd === 'check_update') return status({ source: 'cached' })
      return null
    })
    const useUpdates = await freshStore()
    await useUpdates.getState().hydrate()
    await useUpdates.getState().checkNow()
    expect(useUpdates.getState().unreachable).toBe(true)

    fail = true
    await useUpdates.getState().checkNow()
    const s = useUpdates.getState()
    expect(s.status?.target).toBe('0.2.0')
    expect(s.checkError).toContain('daemon unreachable')
    expect(s.checking).toBe(false)
    expect(s.unreachable).toBe(false)
  })

  it('retries the first read after it failed', async () => {
    let fail = true
    mockIPC((cmd) => {
      if (fail) throw new Error('not yet')
      if (cmd === 'cached_update_status') return status()
      return null
    })
    const useUpdates = await freshStore()

    await useUpdates.getState().hydrate()
    expect(useUpdates.getState().loadError).toContain('not yet')

    fail = false
    await useUpdates.getState().hydrate()
    expect(useUpdates.getState().loadError).toBeNull()
    expect(useUpdates.getState().status?.current).toBe('0.1.0')
  })
})
