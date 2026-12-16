import { afterEach, describe, expect, it, vi } from 'vitest'
import { clearMocks, mockIPC } from '@tauri-apps/api/mocks'
import { emit } from '@tauri-apps/api/event'

async function freshStore() {
  vi.resetModules()
  return (await import('./debug')).useDebug
}

const tick = (ms = 20) => new Promise((r) => setTimeout(r, ms))

afterEach(() => clearMocks())

function daemon(opts: { outcome?: 'succeeded' | 'failed'; unavailableFor?: string[] } = {}) {
  const outcome = opts.outcome ?? 'succeeded'
  let enabled = false
  let polls = 0
  let wanted = false
  let announced = false
  mockIPC(
    async (cmd, args) => {
      const a = (args ?? {}) as { enabled?: boolean; jobId?: string; cursor?: number }
      if (cmd === 'get_xdebug') return enabled
      if (cmd === 'set_xdebug_job') {
        wanted = a.enabled ?? false
        polls = 0
        return { job_id: 'job-7' }
      }
      if (cmd === 'job_status') {
        polls += 1
        if (polls === 1) {
          return {
            job_id: 'job-7',
            state: 'running',
            phase: 'Downloading xdebug (40%)',
            log: ['xdebug: 40%'],
            next_cursor: 1,
            error: null,
          }
        }
        if (outcome === 'succeeded') {
          enabled = wanted
          announced = true
          await emit('xdebug:changed', {
            enabled,
            installed: true,
            unavailable_for: opts.unavailableFor ?? [],
          })
        }
        return {
          job_id: 'job-7',
          state: outcome,
          phase: outcome === 'succeeded' ? 'Done' : 'Failed',
          log: [],
          next_cursor: 1,
          error: outcome === 'failed' ? 'could not install the Xdebug extension: offline' : null,
        }
      }
      return null
    },
    { shouldMockEvents: true },
  )
  return {
    get enabled() {
      return enabled
    },
    get announced() {
      return announced
    },
  }
}

describe('debug store — the Xdebug toggle is a job (bug 7)', () => {
  it('does not claim "on" until the daemon has installed and switched it', async () => {
    const d = daemon()
    const useDebug = await freshStore()
    await useDebug.getState().hydrate()
    expect(useDebug.getState().xdebugEnabled).toBe(false)

    const seen: Array<{
      pending: boolean
      enabled: boolean
      target: boolean | null
      phase: string | null
      announced: boolean
    }> = []
    const unsubscribe = useDebug.subscribe((s) =>
      seen.push({
        pending: s.xdebugPending,
        enabled: s.xdebugEnabled,
        target: s.xdebugTarget,
        phase: s.xdebugPhase,
        announced: d.announced,
      }),
    )
    await useDebug.getState().toggleXdebug()
    unsubscribe()

    expect(seen.some((s) => s.pending && !s.enabled)).toBe(true)
    expect(seen.some((s) => s.pending && s.target === true)).toBe(true)
    expect(seen.some((s) => s.pending && s.phase === 'Downloading xdebug (40%)')).toBe(true)
    expect(seen.some((s) => s.enabled && !s.announced)).toBe(false)
    expect(useDebug.getState().xdebugPending).toBe(false)
    expect(useDebug.getState().xdebugTarget).toBeNull()
    expect(useDebug.getState().xdebugPhase).toBeNull()
    expect(useDebug.getState().xdebugEnabled).toBe(true)
    expect(useDebug.getState().error).toBeNull()
  })

  it('a second click while the job runs is ignored, not lost into a wrong state', async () => {
    daemon()
    const useDebug = await freshStore()
    await useDebug.getState().hydrate()
    const first = useDebug.getState().toggleXdebug()
    await tick()
    await useDebug.getState().toggleXdebug()
    await first
    expect(useDebug.getState().xdebugEnabled).toBe(true)
    expect(useDebug.getState().xdebugPending).toBe(false)
  })

  it('keeps the versions the daemon could not install Xdebug for, and forgets them when off', async () => {
    const d = daemon({ unavailableFor: ['8.3'] })
    const useDebug = await freshStore()
    await useDebug.getState().hydrate()
    await useDebug.getState().toggleXdebug()
    expect(d.enabled).toBe(true)
    expect(useDebug.getState().xdebugMissingFor).toEqual(['8.3'])

    await useDebug.getState().toggleXdebug()
    expect(useDebug.getState().xdebugEnabled).toBe(false)
    expect(useDebug.getState().xdebugMissingFor).toEqual([])
  })

  it('a failed install leaves the toggle off and says why', async () => {
    daemon({ outcome: 'failed' })
    const useDebug = await freshStore()
    await useDebug.getState().hydrate()
    await useDebug.getState().toggleXdebug()
    expect(useDebug.getState().xdebugEnabled).toBe(false)
    expect(useDebug.getState().xdebugPending).toBe(false)
    expect(useDebug.getState().error).toContain('offline')
  })

  it('follows a toggle made elsewhere, such as the CLI', async () => {
    mockIPC((cmd) => (cmd === 'get_xdebug' ? false : null), { shouldMockEvents: true })
    const useDebug = await freshStore()
    await useDebug.getState().hydrate()
    await emit('xdebug:changed', { enabled: true, installed: true })
    await tick()
    expect(useDebug.getState().xdebugEnabled).toBe(true)
    expect(useDebug.getState().xdebugMissingFor).toEqual([])
  })
})
