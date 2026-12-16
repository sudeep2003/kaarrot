import { create } from "zustand"
import type { PhpExtension, PhpVersion } from "@/lib/types"
import {
  php as api,
  binaries as binApi,
  phpExtensions as extApi,
  subscribeBinaryEvents,
  subscribePhpEvents,
} from "@/lib/ipc"
import { eventGate } from "@/lib/eventGate"

interface PhpState {
  versions: PhpVersion[]
  active: string
  loading: boolean
  error: string | null
  hydrated: boolean
  hydrate: () => Promise<void>
  refresh: () => Promise<void>
  use: (ver: string) => Promise<void>
  remove: (ver: string) => Promise<void>
  extensions: Record<string, PhpExtension[]>
  extensionsLoading: Record<string, boolean>
  extensionsError: Record<string, string | null>
  extensionPending: Record<string, boolean>
  loadExtensions: (ver: string) => Promise<void>
  setExtension: (ver: string, name: string, on: boolean) => Promise<void>
}

export function isPhpBinary(name: string): boolean {
  return name.startsWith("php-")
}

function markActive(versions: PhpVersion[], active: string): PhpVersion[] {
  return versions.map((v) => ({
    ...v,
    state: v.ver === active ? "active" : v.state === "active" ? "installed" : v.state,
  }))
}

export const usePhp = create<PhpState>((set, get) => ({
  versions: [],
  active: "",
  loading: false,
  error: null,
  hydrated: false,
  extensions: {},
  extensionsLoading: {},
  extensionsError: {},
  extensionPending: {},

  hydrate: async () => {
    if (get().hydrated) return
    set({ hydrated: true, loading: true, error: null })
    const gate = eventGate()
    const unlisten: Array<() => void> = []
    try {
      unlisten.push(
        await subscribePhpEvents({
          switched: (version, projectId) => {
            if (projectId) return
            gate.run(() =>
              set((s) => ({ active: version, versions: markActive(s.versions, version) })),
            )
          },
          extensions: (version, list) =>
            set((s) => ({ extensions: { ...s.extensions, [version]: list } })),
        }),
      )
      unlisten.push(
        await subscribeBinaryEvents({
          installed: (b) => {
            if (!isPhpBinary(b.name)) return
            const ver = b.name.slice("php-".length)
            set((s) => {
              const extensions = { ...s.extensions }
              delete extensions[ver]
              return { extensions }
            })
            gate.run(() => void get().refresh())
          },
          removed: (b) => {
            if (!isPhpBinary(b.name)) return
            gate.run(() => void get().refresh())
          },
        }),
      )
      const versions = await api.versions()
      const active = versions.find((v) => v.state === "active")?.ver ?? ""
      set({ versions, active, loading: false })
      gate.open()
    } catch (e) {
      unlisten.forEach((u) => u())
      set({ loading: false, error: String(e), hydrated: false })
    }
  },

  refresh: async () => {
    try {
      const versions = await api.versions()
      const active = versions.find((v) => v.state === "active")?.ver ?? get().active
      set({ versions, active, error: null })
    } catch (e) {
      set({ error: String(e) })
    }
  },

  use: async (ver) => {
    const prev = { active: get().active, versions: get().versions }
    set((s) => ({ active: ver, versions: markActive(s.versions, ver) }))
    try {
      await api.switch(ver)
    } catch (e) {
      set(prev)
      throw e
    }
  },

  loadExtensions: async (ver) => {
    set((s) => ({
      extensionsLoading: { ...s.extensionsLoading, [ver]: true },
      extensionsError: { ...s.extensionsError, [ver]: null },
    }))
    try {
      const list = await extApi.list(ver)
      set((s) => ({
        extensions: { ...s.extensions, [ver]: list },
        extensionsLoading: { ...s.extensionsLoading, [ver]: false },
      }))
    } catch (e) {
      set((s) => ({
        extensionsLoading: { ...s.extensionsLoading, [ver]: false },
        extensionsError: { ...s.extensionsError, [ver]: String(e) },
      }))
    }
  },

  setExtension: async (ver, name, on) => {
    const key = `${ver}:${name}`
    const prev = get().extensions[ver]
    set((s) => ({
      extensionPending: { ...s.extensionPending, [key]: true },
      extensions: prev
        ? { ...s.extensions, [ver]: prev.map((e) => (e.name === name ? { ...e, on } : e)) }
        : s.extensions,
    }))
    try {
      const list = await extApi.set(ver, name, on)
      set((s) => ({ extensions: { ...s.extensions, [ver]: list } }))
    } catch (e) {
      if (prev) set((s) => ({ extensions: { ...s.extensions, [ver]: prev } }))
      throw e
    } finally {
      set((s) => {
        const extensionPending = { ...s.extensionPending }
        delete extensionPending[key]
        return { extensionPending }
      })
    }
  },

  remove: async (ver) => {
    const prev = { active: get().active, versions: get().versions }
    set((s) => ({ versions: s.versions.filter((v) => v.ver !== ver) }))
    try {
      await binApi.remove(`php-${ver}`)
    } catch (e) {
      set(prev)
      throw e
    }
  },
}))
