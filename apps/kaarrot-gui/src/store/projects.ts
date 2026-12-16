import { create } from "zustand"
import type { Project, Worker, WorkerKind } from "@/lib/types"
import {
  projects as api,
  database,
  workers as workersApi,
  subscribeProjectEvents,
  type CreateProjectArgs,
} from "@/lib/ipc"
import { deliverProjectSetup, deliverProjectWarning } from "@/lib/projectSignals"
import { eventGate } from "@/lib/eventGate"

const openUrl = database.openUrl

interface ProjectsState {
  projects: Project[]
  query: string
  loading: boolean
  error: string | null
  hydrated: boolean
  wpLoginCapable: string[]
  wpLoginPending: string | null
  workers: Record<string, Worker[]>
  workersError: Record<string, string>
  workerPending: string[]

  hydrate: () => Promise<void>
  setQuery: (q: string) => void
  create: (args: CreateProjectArgs) => Promise<Project>
  setPhp: (id: string, ver: string) => Promise<void>
  update: (p: Project) => Promise<void>
  remove: (id: string) => Promise<void>
  refreshWpLoginCapable: () => Promise<void>
  wordpressLogin: (id: string) => Promise<void>
  loadWorkers: (id: string) => Promise<void>
  setWorkerEnabled: (id: string, kind: WorkerKind, enabled: boolean) => Promise<void>
  setWorkerArgs: (id: string, kind: WorkerKind, extraArgs: string) => Promise<void>
  workerAction: (id: string, kind: WorkerKind, action: WorkerAction) => Promise<void>
}

export type WorkerAction = "start" | "stop" | "restart"

export function workerKey(projectId: string, kind: WorkerKind): string {
  return `${projectId}:${kind}`
}

function withWorker(list: Worker[], w: Worker): Worker[] {
  const i = list.findIndex((x) => x.kind === w.kind)
  if (i === -1) return [...list, w]
  const copy = list.slice()
  copy[i] = w
  return copy
}

function patchWorker(list: Worker[], kind: WorkerKind, patch: Partial<Worker>): Worker[] {
  return list.map((w) => (w.kind === kind ? { ...w, ...patch } : w))
}

function upsert(list: Project[], p: Project): Project[] {
  const i = list.findIndex((x) => x.id === p.id)
  if (i === -1) return [p, ...list]
  const copy = list.slice()
  copy[i] = p
  return copy
}

export const useProjects = create<ProjectsState>((set, get) => ({
  projects: [],
  query: "",
  loading: false,
  error: null,
  hydrated: false,
  wpLoginCapable: [],
  wpLoginPending: null,
  workers: {},
  workersError: {},
  workerPending: [],

  hydrate: async () => {
    if (get().hydrated) return
    set({ hydrated: true, loading: true, error: null })
    const gate = eventGate()
    let unlisten: (() => void) | undefined
    try {
      unlisten = await subscribeProjectEvents({
        created: (p) =>
          gate.run(() => {
            set((s) => ({ projects: upsert(s.projects, p) }))
            void get().refreshWpLoginCapable()
          }),
        updated: (p) =>
          gate.run(() => {
            set((s) => ({ projects: upsert(s.projects, p) }))
            void get().refreshWpLoginCapable()
          }),
        deleted: (id) =>
          gate.run(() => {
            set((s) => {
              const { [id]: _gone, ...workers } = s.workers
              return {
                projects: s.projects.filter((x) => x.id !== id),
                wpLoginCapable: s.wpLoginCapable.filter((x) => x !== id),
                workers,
              }
            })
          }),
        workerChanged: (w) =>
          set((s) => {
            const list = s.workers[w.projectId]
            if (!list) return {}
            return { workers: { ...s.workers, [w.projectId]: withWorker(list, w) } }
          }),
        setup: (s) => deliverProjectSetup(s),
        warning: (w) => deliverProjectWarning(w),
      })
      const list = await api.list()
      set({ projects: list, loading: false })
      gate.open()
      await get().refreshWpLoginCapable()
    } catch (e) {
      unlisten?.()
      set({ loading: false, error: String(e), hydrated: false })
    }
  },

  setQuery: (query) => set({ query }),

  create: async (args) => {
    const created = await api.create(args)
    set((s) => ({ projects: upsert(s.projects, created) }))
    return created
  },

  setPhp: async (id, ver) => {
    const prev = get().projects.find((p) => p.id === id)
    if (!prev) return
    set((s) => ({
      projects: s.projects.map((p) => (p.id === id ? { ...p, phpVer: ver } : p)),
    }))
    try {
      const updated = await api.update({ id, phpVersion: ver })
      set((s) => ({ projects: s.projects.map((p) => (p.id === id ? updated : p)) }))
    } catch (e) {
      set((s) => ({ projects: s.projects.map((p) => (p.id === id ? prev : p)) }))
      throw e
    }
  },

  update: async (p) => {
    const prev = get().projects.find((x) => x.id === p.id)
    if (!prev) return
    set((s) => ({ projects: s.projects.map((x) => (x.id === p.id ? p : x)) }))
    try {
      const updated = await api.update({
        id: p.id,
        name: p.name,
        phpVersion: p.phpVer,
        ssl: p.ssl,
        domains: p.domains,
        node: p.node !== prev.node ? (p.node ?? "") : undefined,
      })
      set((s) => ({ projects: s.projects.map((x) => (x.id === p.id ? updated : x)) }))
    } catch (e) {
      set((s) => ({ projects: s.projects.map((x) => (x.id === p.id ? prev : x)) }))
      throw e
    }
  },

  remove: async (id) => {
    const prev = get().projects
    set((s) => ({ projects: s.projects.filter((p) => p.id !== id) }))
    try {
      await api.remove(id)
    } catch (e) {
      set({ projects: prev })
      throw e
    }
  },

  refreshWpLoginCapable: async () => {
    try {
      set({ wpLoginCapable: await api.wordpressLoginCapable() })
    } catch {
      set({ wpLoginCapable: [] })
    }
  },

  loadWorkers: async (id) => {
    try {
      const list = await workersApi.list(id)
      set((s) => {
        const { [id]: _cleared, ...workersError } = s.workersError
        return { workers: { ...s.workers, [id]: list }, workersError }
      })
    } catch (e) {
      set((s) => ({ workersError: { ...s.workersError, [id]: String(e) } }))
    }
  },

  setWorkerEnabled: async (id, kind, enabled) => {
    const prev = get().workers[id]
    const key = workerKey(id, kind)
    set((s) => {
      const list = s.workers[id]
      if (!list) return { workerPending: [...s.workerPending, key] }
      let next = patchWorker(list, kind, {
        enabled,
        state: enabled ? "starting" : "stopped",
        uptimeSecs: null,
      })
      if (enabled && kind === "horizon") {
        next = patchWorker(next, "queue", { enabled: false, state: "stopped", uptimeSecs: null })
      }
      return { workers: { ...s.workers, [id]: next }, workerPending: [...s.workerPending, key] }
    })
    try {
      const list = await workersApi.setEnabled(id, kind, enabled)
      set((s) => ({ workers: { ...s.workers, [id]: list } }))
    } catch (e) {
      if (prev) set((s) => ({ workers: { ...s.workers, [id]: prev } }))
      throw e
    } finally {
      set((s) => ({ workerPending: s.workerPending.filter((k) => k !== key) }))
    }
  },

  setWorkerArgs: async (id, kind, extraArgs) => {
    const prev = get().workers[id]
    const key = workerKey(id, kind)
    set((s) => ({
      workers: prev ? { ...s.workers, [id]: patchWorker(prev, kind, { extraArgs }) } : s.workers,
      workerPending: [...s.workerPending, key],
    }))
    try {
      const updated = await workersApi.setArgs(id, kind, extraArgs)
      set((s) => {
        const list = s.workers[id]
        return list ? { workers: { ...s.workers, [id]: withWorker(list, updated) } } : {}
      })
    } catch (e) {
      if (prev) set((s) => ({ workers: { ...s.workers, [id]: prev } }))
      throw e
    } finally {
      set((s) => ({ workerPending: s.workerPending.filter((k) => k !== key) }))
    }
  },

  workerAction: async (id, kind, action) => {
    const prev = get().workers[id]
    const key = workerKey(id, kind)
    const optimistic: Partial<Worker> =
      action === "stop"
        ? { state: "stopped", pid: null, uptimeSecs: null }
        : { state: "starting", uptimeSecs: null }
    set((s) => ({
      workers: prev ? { ...s.workers, [id]: patchWorker(prev, kind, optimistic) } : s.workers,
      workerPending: [...s.workerPending, key],
    }))
    try {
      const updated = await workersApi[action](id, kind)
      set((s) => {
        const list = s.workers[id]
        return list ? { workers: { ...s.workers, [id]: withWorker(list, updated) } } : {}
      })
    } catch (e) {
      if (prev) set((s) => ({ workers: { ...s.workers, [id]: prev } }))
      throw e
    } finally {
      set((s) => ({ workerPending: s.workerPending.filter((k) => k !== key) }))
    }
  },

  wordpressLogin: async (id) => {
    set({ wpLoginPending: id })
    try {
      await openUrl(await api.wordpressLoginUrl(id))
    } finally {
      set({ wpLoginPending: null })
    }
  },
}))
