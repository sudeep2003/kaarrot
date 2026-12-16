import { create } from "zustand"
import { watcher as api } from "@/lib/ipc"

interface WatcherState {
  enabled: boolean
  dir: string
  autoSsl: boolean
  loading: boolean
  error: string | null
  hydrated: boolean
  hydrate: () => Promise<void>
  toggle: () => Promise<void>
  setDir: (dir: string) => void
  commitDir: () => Promise<void>
  toggleAutoSsl: () => Promise<void>
}

export const useWatcher = create<WatcherState>((set, get) => ({
  enabled: false,
  dir: "",
  autoSsl: false,
  loading: false,
  error: null,
  hydrated: false,

  hydrate: async () => {
    if (get().hydrated) return
    set({ hydrated: true, loading: true, error: null })
    try {
      const c = await api.get()
      set({ enabled: c.enabled, dir: c.dir ?? "", autoSsl: c.auto_ssl, loading: false })
    } catch (e) {
      set({ loading: false, error: String(e), hydrated: false })
    }
  },

  toggle: async () => {
    const prev = get().enabled
    const enabled = !prev
    set({ enabled })
    try {
      await api.set({ enabled, dir: get().dir || null, autoSsl: get().autoSsl })
      set({ error: null })
    } catch (e) {
      set({ enabled: prev, error: String(e) })
    }
  },
  toggleAutoSsl: async () => {
    const prev = get().autoSsl
    const autoSsl = !prev
    set({ autoSsl })
    try {
      await api.set({ enabled: get().enabled, dir: get().dir || null, autoSsl })
      set({ error: null })
    } catch (e) {
      set({ autoSsl: prev, error: String(e) })
    }
  },

  setDir: (dir) => set({ dir }),
  commitDir: async () => {
    try {
      await api.set({ enabled: get().enabled, dir: get().dir || null, autoSsl: get().autoSsl })
      set({ error: null })
    } catch (e) {
      set({ error: String(e) })
    }
  },
}))
