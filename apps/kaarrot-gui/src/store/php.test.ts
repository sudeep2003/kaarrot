import { afterEach, describe, expect, it, vi } from 'vitest'
import { clearMocks, mockIPC } from '@tauri-apps/api/mocks'
import { emit } from '@tauri-apps/api/event'

async function freshStore() {
  vi.resetModules()
  return (await import('./php')).usePhp
}

const tick = (ms = 20) => new Promise((r) => setTimeout(r, ms))

afterEach(() => clearMocks())

const version = (v: string, active = false) => ({
  version: v,
  binary_path: `C:/php/${v}`,
  is_active: active,
  installed_at: 't',
})

describe('php store — the list follows installs (bug 2)', () => {
  it('re-reads the installed versions when a PHP build lands', async () => {
    let installed = [version('8.4', true)]
    mockIPC((cmd) => (cmd === 'get_php_versions' ? installed : null), {
      shouldMockEvents: true,
    })
    const usePhp = await freshStore()
    await usePhp.getState().hydrate()
    expect(usePhp.getState().versions.map((v) => v.ver)).toEqual(['8.4'])

    installed = [version('8.3'), version('8.4', true)]
    await emit('binary:installed', { name: 'php-8.3', version: '8.3.28' })
    await tick(50)

    expect(usePhp.getState().versions.map((v) => v.ver)).toEqual(['8.3', '8.4'])
    expect(usePhp.getState().active).toBe('8.4')
  })

  it('ignores installs of anything that is not a PHP build', async () => {
    let reads = 0
    mockIPC(
      (cmd) => {
        if (cmd === 'get_php_versions') {
          reads += 1
          return [version('8.4', true)]
        }
        return null
      },
      { shouldMockEvents: true },
    )
    const usePhp = await freshStore()
    await usePhp.getState().hydrate()
    await emit('binary:installed', { name: 'node-22', version: '22.0.0' })
    await emit('binary:installed', { name: 'apache', version: '2.4.69' })
    await tick(50)
    expect(reads).toBe(1)
  })

  it('applies an install that finished while the first list was still loading', async () => {
    let installed = [version('8.4', true)]
    let release: (() => void) | undefined
    mockIPC(
      async (cmd) => {
        if (cmd === 'get_php_versions') {
          const snapshot = installed
          if (!release) await new Promise<void>((r) => (release = r))
          return snapshot
        }
        return null
      },
      { shouldMockEvents: true },
    )
    const usePhp = await freshStore()
    const loading = usePhp.getState().hydrate()
    await tick()
    installed = [version('8.2'), version('8.4', true)]
    await emit('binary:installed', { name: 'php-8.2', version: '8.2.30' })
    release?.()
    await loading
    await tick(50)
    expect(usePhp.getState().versions.map((v) => v.ver)).toEqual(['8.2', '8.4'])
  })
})

describe('php store — uninstall', () => {
  it('removes a version through the daemon and re-reads on binary:removed', async () => {
    let installed = [version('8.4', true), version('8.3')]
    const calls: unknown[] = []
    mockIPC(
      (cmd, args) => {
        if (cmd === 'get_php_versions') return installed
        if (cmd === 'remove_binary') {
          calls.push(args)
          installed = [version('8.4', true)]
          return { name: 'php-8.3', version: '8.3.35', install_path: 'x', installed_at: 't' }
        }
        return null
      },
      { shouldMockEvents: true },
    )
    const usePhp = await freshStore()
    await usePhp.getState().hydrate()
    await usePhp.getState().remove('8.3')
    expect(calls).toEqual([{ name: 'php-8.3' }])
    expect(usePhp.getState().versions.map((v) => v.ver)).toEqual(['8.4'])

    await emit('binary:removed', { name: 'php-8.3', version: '8.3.35' })
    await tick(50)
    expect(usePhp.getState().versions.map((v) => v.ver)).toEqual(['8.4'])
  })

  it('restores the list when the daemon refuses', async () => {
    mockIPC(
      (cmd) => {
        if (cmd === 'get_php_versions') return [version('8.4', true), version('8.3')]
        if (cmd === 'remove_binary') throw new Error('PHP 8.3 is used by `shop`')
        return null
      },
      { shouldMockEvents: true },
    )
    const usePhp = await freshStore()
    await usePhp.getState().hydrate()
    await expect(usePhp.getState().remove('8.3')).rejects.toThrow('used by `shop`')
    expect(usePhp.getState().versions.map((v) => v.ver)).toEqual(['8.4', '8.3'])
  })
})

describe('php store — extensions', () => {
  const ext = (name: string, enabled: boolean, loaded = enabled) => ({
    name,
    zend: false,
    enabled,
    loaded,
    locked: null,
  })

  it('reads a version, switches one and takes the daemon list', async () => {
    const calls: unknown[] = []
    mockIPC(
      (cmd, args) => {
        if (cmd === 'get_php_versions') return [version('8.4', true)]
        if (cmd === 'list_php_extensions') return [ext('intl', false), ext('gd', true)]
        if (cmd === 'set_php_extension') {
          calls.push(args)
          return [ext('intl', true, false), ext('gd', true)]
        }
        return null
      },
      { shouldMockEvents: true },
    )
    const usePhp = await freshStore()
    await usePhp.getState().hydrate()
    await usePhp.getState().loadExtensions('8.4')
    expect(usePhp.getState().extensions['8.4']?.map((e) => e.on)).toEqual([false, true])

    await usePhp.getState().setExtension('8.4', 'intl', true)
    expect(calls).toEqual([{ version: '8.4', name: 'intl', enabled: true }])
    const intl = usePhp.getState().extensions['8.4']?.find((e) => e.name === 'intl')
    expect(intl).toMatchObject({ on: true, loaded: false })
    expect(usePhp.getState().extensionPending).toEqual({})
  })

  it('flips at once and marks the switch pending until the daemon answers', async () => {
    let answer: ((list: unknown) => void) | undefined
    mockIPC(
      (cmd) => {
        if (cmd === 'get_php_versions') return [version('8.4', true)]
        if (cmd === 'list_php_extensions') return [ext('intl', false)]
        if (cmd === 'set_php_extension') return new Promise((resolve) => (answer = resolve))
        return null
      },
      { shouldMockEvents: true },
    )
    const usePhp = await freshStore()
    await usePhp.getState().hydrate()
    await usePhp.getState().loadExtensions('8.4')

    const done = usePhp.getState().setExtension('8.4', 'intl', true)
    await tick(5)
    expect(usePhp.getState().extensions['8.4']?.[0]).toMatchObject({ name: 'intl', on: true })
    expect(usePhp.getState().extensionPending['8.4:intl']).toBe(true)

    answer?.([ext('intl', true)])
    await done
    expect(usePhp.getState().extensions['8.4']?.[0]).toMatchObject({ on: true, loaded: true })
    expect(usePhp.getState().extensionPending).toEqual({})
  })

  it('puts the switch back when the daemon refuses', async () => {
    mockIPC(
      (cmd) => {
        if (cmd === 'get_php_versions') return [version('8.4', true)]
        if (cmd === 'list_php_extensions') return [ext('mysqli', true)]
        if (cmd === 'set_php_extension') throw new Error('Always on')
        return null
      },
      { shouldMockEvents: true },
    )
    const usePhp = await freshStore()
    await usePhp.getState().hydrate()
    await usePhp.getState().loadExtensions('8.4')
    await expect(usePhp.getState().setExtension('8.4', 'mysqli', false)).rejects.toThrow('Always on')
    expect(usePhp.getState().extensions['8.4']?.[0]?.on).toBe(true)
  })

  it('follows php:extensions pushed by another client', async () => {
    mockIPC((cmd) => (cmd === 'get_php_versions' ? [version('8.3', true)] : null), {
      shouldMockEvents: true,
    })
    const usePhp = await freshStore()
    await usePhp.getState().hydrate()
    await emit('php:extensions', { version: '8.3', extensions: [ext('intl', true)] })
    await tick(30)
    expect(usePhp.getState().extensions['8.3']?.[0]).toMatchObject({ name: 'intl', on: true })
  })
})
