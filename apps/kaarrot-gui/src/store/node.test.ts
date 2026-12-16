import { afterEach, describe, expect, it, vi } from 'vitest'
import { clearMocks, mockIPC } from '@tauri-apps/api/mocks'
import { emit } from '@tauri-apps/api/event'

async function freshStore() {
  vi.resetModules()
  return (await import('./node')).useNode
}

const tick = (ms = 20) => new Promise((r) => setTimeout(r, ms))

afterEach(() => clearMocks())

const version = (v: string, active = false) => ({
  version: v,
  binary_path: `C:/node/${v}`,
  is_active: active,
  installed_at: 't',
})

describe('node store — the list follows installs (bug 2)', () => {
  it('stops saying "no Node.js installed" once a build lands', async () => {
    let installed: ReturnType<typeof version>[] = []
    mockIPC((cmd) => (cmd === 'node_list' ? installed : null), { shouldMockEvents: true })
    const useNode = await freshStore()
    await useNode.getState().hydrate()
    expect(useNode.getState().versions).toEqual([])

    installed = [version('22', true)]
    await emit('binary:installed', { name: 'node-22', version: '22.0.0' })
    await tick(50)

    expect(useNode.getState().versions.map((v) => v.ver)).toEqual(['22'])
    expect(useNode.getState().active).toBe('22')
  })

  it('ignores installs of anything that is not a Node build', async () => {
    let reads = 0
    mockIPC(
      (cmd) => {
        if (cmd === 'node_list') {
          reads += 1
          return []
        }
        return null
      },
      { shouldMockEvents: true },
    )
    const useNode = await freshStore()
    await useNode.getState().hydrate()
    await emit('binary:installed', { name: 'php-8.3', version: '8.3.28' })
    await tick(50)
    expect(reads).toBe(1)
  })

  it('keeps the list it has when a re-read fails', async () => {
    let fail = false
    mockIPC(
      (cmd) => {
        if (cmd === 'node_list') {
          if (fail) throw new Error('daemon away')
          return [version('24', true)]
        }
        return null
      },
      { shouldMockEvents: true },
    )
    const useNode = await freshStore()
    await useNode.getState().hydrate()
    fail = true
    await emit('binary:installed', { name: 'node-22', version: '22.0.0' })
    await tick(50)
    expect(useNode.getState().versions.map((v) => v.ver)).toEqual(['24'])
    expect(useNode.getState().error).toContain('daemon away')
  })
})

describe('node store — uninstall', () => {
  it('drops the version at once and follows binary:removed', async () => {
    let installed = [version('24', true), version('22')]
    const calls: unknown[] = []
    mockIPC(
      (cmd, args) => {
        if (cmd === 'node_list') return installed
        if (cmd === 'remove_binary') {
          calls.push(args)
          installed = [version('24', true)]
          return { name: 'node-22', version: '22.23.3', install_path: 'x', installed_at: 't' }
        }
        return null
      },
      { shouldMockEvents: true },
    )
    const useNode = await freshStore()
    await useNode.getState().hydrate()
    await useNode.getState().remove('22')
    expect(calls).toEqual([{ name: 'node-22' }])
    expect(useNode.getState().versions.map((v) => v.ver)).toEqual(['24'])

    installed = [version('22', true)]
    await emit('binary:removed', { name: 'node-24', version: '24.21.0' })
    await tick(50)
    expect(useNode.getState().active).toBe('22')
  })

  it('puts the row back and rejects with the daemon reason when refused', async () => {
    mockIPC(
      (cmd) => {
        if (cmd === 'node_list') return [version('24', true), version('22')]
        if (cmd === 'remove_binary') throw new Error('Node 22 is used by `shop`')
        return null
      },
      { shouldMockEvents: true },
    )
    const useNode = await freshStore()
    await useNode.getState().hydrate()
    await expect(useNode.getState().remove('22')).rejects.toThrow('used by `shop`')
    expect(useNode.getState().versions.map((v) => v.ver)).toEqual(['24', '22'])
  })
})
