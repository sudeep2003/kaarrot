import { create } from "zustand"
import type { SystemMetrics } from "@/lib/types"
import { system as api, subscribeSystemEvents } from "@/lib/ipc"

interface SystemState {
  metrics: SystemMetrics | null
  uptime: string | null
  loading: boolean
  error: string | null
  hydrated: boolean
  hydrate: () => Promise<void>
}

export const useSystem = create<SystemState>((set, get) => ({
  metrics: null,
  uptime: null,
  loading: false,
  error: null,
  hydrated: false,

  hydrate: async () => {
    if (get().hydrated) return
    set({ hydrated: true, loading: true, error: null })
    try {
      const first = await api.metrics()
      set({ metrics: first.metrics, uptime: first.uptime, loading: false })
      await subscribeSystemEvents((s) => set({ metrics: s.metrics, uptime: s.uptime }))
    } catch (e) {
      set({ loading: false, error: String(e), hydrated: false })
    }
  },
}))
