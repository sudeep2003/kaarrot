import { create } from "zustand"
import type { LogLine, ServiceStatus } from "@/lib/types"
import { services as api, subscribeServiceEvents, type ServiceFailure } from "@/lib/ipc"
import { eventGate } from "@/lib/eventGate"

const MAX_LOGS = 500

export interface BulkOutcome {
  services: ServiceStatus[]
  errors: ServiceFailure[]
}

export interface StartAllOutcome extends BulkOutcome {
  attempted: string[]
}

interface ServicesState {
  services: ServiceStatus[]
  logTarget: string
  logs: LogLine[]
  loading: boolean
  error: string | null
  hydrated: boolean
  hydrate: () => Promise<void>
  toggle: (id: string) => Promise<void>
  restart: (id: string) => Promise<void>
  startAll: () => Promise<StartAllOutcome>
  stopAll: () => Promise<BulkOutcome>
  selectLogs: (id: string) => void
  clearLogs: () => void
}

function upsert(list: ServiceStatus[], s: ServiceStatus): ServiceStatus[] {
  const i = list.findIndex((x) => x.id === s.id)
  if (i === -1) return [...list, s]
  const copy = list.slice()
  copy[i] = s
  return copy
}

function mergeMetrics(list: ServiceStatus[], metrics: ServiceStatus[]): ServiceStatus[] {
  const byId = new Map(metrics.map((m) => [m.id, m]))
  const merged = list.map((x) => byId.get(x.id) ?? x)
  for (const m of metrics) if (!merged.some((x) => x.id === m.id)) merged.push(m)
  return merged
}

export const useServices = create<ServicesState>((set, get) => ({
  services: [],
  logTarget: "apache",
  logs: [],
  loading: false,
  error: null,
  hydrated: false,

  hydrate: async () => {
    if (get().hydrated) return
    set({ hydrated: true, loading: true, error: null })
    const gate = eventGate()
    let unlisten: (() => void) | undefined
    try {
      unlisten = await subscribeServiceEvents({
        started: (s) => gate.run(() => set((st) => ({ services: upsert(st.services, s) }))),
        stopped: (s) => gate.run(() => set((st) => ({ services: upsert(st.services, s) }))),
        metrics: (m) => gate.run(() => set((st) => ({ services: mergeMetrics(st.services, m) }))),
        log: (l) => set((st) => ({ logs: [...st.logs, l].slice(-MAX_LOGS) })),
      })
      const list = await api.status()
      set({ services: list, loading: false })
      gate.open()
    } catch (e) {
      unlisten?.()
      set({ loading: false, error: String(e), hydrated: false })
    }
  },

  toggle: async (id) => {
    const svc = get().services.find((s) => s.id === id)
    if (!svc) return
    const wasRunning = svc.status === "running"
    set((s) => ({
      services: s.services.map((x) =>
        x.id === id ? { ...x, status: wasRunning ? "stopped" : "starting" } : x,
      ),
    }))
    try {
      const updated = wasRunning ? await api.stop(id) : await api.start(id)
      set((s) => ({ services: s.services.map((x) => (x.id === id ? updated : x)) }))
    } catch (e) {
      set((s) => ({ services: s.services.map((x) => (x.id === id ? svc : x)) }))
      throw e
    }
  },

  restart: async (id) => {
    const svc = get().services.find((s) => s.id === id)
    if (!svc) return
    set((s) => ({
      services: s.services.map((x) => (x.id === id ? { ...x, status: "starting" } : x)),
    }))
    try {
      const updated = await api.restart(id)
      set((s) => ({ services: s.services.map((x) => (x.id === id ? updated : x)) }))
    } catch (e) {
      set((s) => ({ services: s.services.map((x) => (x.id === id ? svc : x)) }))
      throw e
    }
  },

  startAll: async () => {
    const { statuses, errors } = await api.startAll()
    const services = await api.status()
    set({ services })
    const attempted = [...statuses.map((s) => s.id), ...errors.map((e) => e.name)]
    return { services, errors, attempted }
  },

  stopAll: async () => {
    const { errors } = await api.stopAll()
    const services = await api.status()
    set({ services })
    return { services, errors }
  },

  selectLogs: (id) => set({ logTarget: id }),
  clearLogs: () => set({ logs: [] }),
}))
