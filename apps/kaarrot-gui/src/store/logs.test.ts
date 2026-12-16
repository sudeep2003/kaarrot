import { afterEach, describe, expect, it, vi } from 'vitest'
import { clearMocks, mockIPC } from '@tauri-apps/api/mocks'
import { emit } from '@tauri-apps/api/event'

async function freshStore() {
  vi.resetModules()
  return (await import('./logs')).useLogs
}

const tick = (ms = 20) => new Promise((r) => setTimeout(r, ms))

afterEach(() => {
  clearMocks()
  localStorage.clear()
})

describe('logs store — the saved view (B31)', () => {
  it('keeps a source switched off across a restart, even when it reappears', async () => {
    localStorage.setItem(
      'kaarrot.logs.view',
      JSON.stringify({ state: { filters: { apache: false }, minLevel: 'WARN' }, version: 0 }),
    )
    mockIPC((cmd) => (cmd === 'get_status' ? [] : null), { shouldMockEvents: true })
    const useLogs = await freshStore()

    await useLogs.getState().hydrate()
    await emit('service:log', { service: 'apache', level: 'info', message: 'hi', timestamp: 't' })
    await tick()

    expect(useLogs.getState().sources).toEqual(['apache'])
    expect(useLogs.getState().filters.apache).toBe(false)
    expect(useLogs.getState().minLevel).toBe('WARN')
  })

  it('drops a malformed saved view rather than hiding lines', async () => {
    localStorage.setItem(
      'kaarrot.logs.view',
      JSON.stringify({ state: { filters: ['not', 'a', 'map'], minLevel: 'LOUD' }, version: 0 }),
    )
    const useLogs = await freshStore()
    expect(useLogs.getState().filters).toEqual({})
    expect(useLogs.getState().minLevel).toBe('DEBUG')
  })
})
