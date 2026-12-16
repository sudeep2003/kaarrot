import { create } from "zustand"
import { updates as api, type UpdateStatus } from "@/lib/ipc"

interface UpdatesState {
  status: UpdateStatus | null
  loading: boolean
  loadError: string | null
  checking: boolean
  checkError: string | null
  unreachable: boolean
  hydrated: boolean
  hydrate: () => Promise<void>
  checkNow: () => Promise<void>
}

export const useUpdates = create<UpdatesState>((set, get) => ({
  status: null,
  loading: false,
  loadError: null,
  checking: false,
  checkError: null,
  unreachable: false,
  hydrated: false,

  hydrate: async () => {
    if (get().hydrated) return
    set({ hydrated: true, loading: true, loadError: null })
    try {
      set({ status: await api.cached(), loading: false })
    } catch (e) {
      set({ hydrated: false, loading: false, loadError: String(e) })
    }
  },

  checkNow: async () => {
    if (get().checking) return
    set({ checking: true, checkError: null, unreachable: false })
    try {
      const status = await api.check()
      set({ status, unreachable: status.source === "cached", loadError: null })
    } catch (e) {
      set({ checkError: String(e) })
    } finally {
      set({ checking: false })
    }
  },
}))
