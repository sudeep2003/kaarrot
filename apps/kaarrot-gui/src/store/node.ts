import { create } from "zustand"
import type { NodeVersion } from "@/lib/types"
import { node as api, binaries as binApi, subscribeBinaryEvents } from "@/lib/ipc"
import { eventGate } from "@/lib/eventGate"

export function isNodeBinary(name: string): boolean {
  return name.startsWith("node-")
}

function markActive(versions: NodeVersion[], active: string): NodeVersion[] {
  return versions.map((v) => ({
    ...v,
    state: v.ver === active ? "active" : v.state === "active" ? "installed" : v.state,
  }))
}

interface NodeState {
  versions: NodeVersion[]
  active: string
  loading: boolean
  error: string | null
  hydrated: boolean
  hydrate: () => Promise<void>
  refresh: () => Promise<void>
  use: (ver: string) => Promise<void>
  remove: (ver: string) => Promise<void>
}

export const useNode = create<NodeState>((set, get) => ({
  versions: [],
  active: "",
  loading: false,
  error: null,
  hydrated: false,

  hydrate: async () => {
    if (get().hydrated) return
    set({ hydrated: true, loading: true, error: null })
    const gate = eventGate()
    let unlisten: (() => void) | undefined
    try {
      unlisten = await subscribeBinaryEvents({
        installed: (b) => {
          if (!isNodeBinary(b.name)) return
          gate.run(() => void get().refresh())
        },
        removed: (b) => {
          if (!isNodeBinary(b.name)) return
          gate.run(() => void get().refresh())
        },
      })
      const versions = await api.versions()
      const active = versions.find((v) => v.state === "active")?.ver ?? ""
      set({ versions, active, loading: false })
      gate.open()
    } catch (e) {
      unlisten?.()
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
      await api.use(ver)
    } catch (e) {
      set(prev)
      throw e
    }
  },

  remove: async (ver) => {
    const prev = { active: get().active, versions: get().versions }
    set((s) => ({ versions: s.versions.filter((v) => v.ver !== ver) }))
    try {
      await binApi.remove(`node-${ver}`)
    } catch (e) {
      set(prev)
      throw e
    }
  },
}))
