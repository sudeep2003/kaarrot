import { create } from "zustand"
import type { BundledBinary } from "@/lib/types"
import {
  binaries as binApi,
  subscribeBinaryEvents,
  subscribeTunnelEvents,
  tunnels as tunnelApi,
  type Tunnel,
  type TunnelProvider,
} from "@/lib/ipc"
import { eventGate } from "@/lib/eventGate"

interface ToolingState {
  binaries: BundledBinary[]
  loading: boolean
  error: string | null
  hydrated: boolean
  tunnels: Record<string, Tunnel>
  tunnelPending: Record<string, "starting" | "stopping">
  tunnelError: Record<string, string>
  tunnelsError: string | null
  cloudflaredInstalled: boolean
  ngrokInstalled: boolean
  ngrokTokenSaved: boolean
  hydrate: () => Promise<void>
  refresh: () => Promise<void>
  refreshTunnels: () => Promise<void>
  startTunnel: (projectId: string, provider: TunnelProvider) => Promise<Tunnel>
  stopTunnel: (projectId: string) => Promise<void>
  saveNgrokToken: (token: string) => Promise<void>
}

function without<T>(map: Record<string, T>, key: string): Record<string, T> {
  const next = { ...map }
  delete next[key]
  return next
}

export const useTooling = create<ToolingState>((set, get) => ({
  binaries: [],
  loading: false,
  error: null,
  hydrated: false,
  tunnels: {},
  tunnelPending: {},
  tunnelError: {},
  tunnelsError: null,
  cloudflaredInstalled: false,
  ngrokInstalled: false,
  ngrokTokenSaved: false,

  hydrate: async () => {
    if (get().hydrated) return
    set({ hydrated: true, loading: true, error: null })
    const gate = eventGate()
    const unlisten: Array<() => void> = []
    try {
      unlisten.push(
        await subscribeBinaryEvents({
          installed: () => gate.run(() => void get().refresh()),
          removed: () => gate.run(() => void get().refresh()),
        }),
      )
      unlisten.push(
        await subscribeTunnelEvents({
          started: (t) =>
            gate.run(() =>
              set((s) => ({
                tunnels: { ...s.tunnels, [t.projectId]: t },
                tunnelError: without(s.tunnelError, t.projectId),
              })),
            ),
          stopped: (projectId, reason) =>
            gate.run(() =>
              set((s) => ({
                tunnels: without(s.tunnels, projectId),
                tunnelError: reason ? { ...s.tunnelError, [projectId]: reason } : s.tunnelError,
              })),
            ),
          providers: (o) =>
            gate.run(() =>
              set({
                cloudflaredInstalled: o.cloudflaredInstalled,
                ngrokInstalled: o.ngrokInstalled,
                ngrokTokenSaved: o.ngrokTokenSaved,
              }),
            ),
        }),
      )
      const bins = await binApi.installed()
      set({ binaries: bins, loading: false })
      await get().refreshTunnels()
      gate.open()
    } catch (e) {
      unlisten.forEach((u) => u())
      set({ binaries: [], loading: false, error: String(e), hydrated: false })
    }
  },

  refresh: async () => {
    try {
      set({ binaries: await binApi.installed(), error: null })
    } catch (e) {
      set({ error: String(e) })
    }
    await get().refreshTunnels()
  },

  refreshTunnels: async () => {
    try {
      const overview = await tunnelApi.list()
      set({
        tunnels: Object.fromEntries(overview.tunnels.map((t) => [t.projectId, t])),
        cloudflaredInstalled: overview.cloudflaredInstalled,
        ngrokInstalled: overview.ngrokInstalled,
        ngrokTokenSaved: overview.ngrokTokenSaved,
        tunnelsError: null,
      })
    } catch (e) {
      set({ tunnelsError: String(e) })
    }
  },

  startTunnel: async (projectId, provider) => {
    set((s) => ({
      tunnelPending: { ...s.tunnelPending, [projectId]: "starting" },
      tunnelError: without(s.tunnelError, projectId),
    }))
    try {
      const t = await tunnelApi.start(projectId, provider)
      set((s) => ({ tunnels: { ...s.tunnels, [projectId]: t } }))
      return t
    } catch (e) {
      set((s) => ({ tunnelError: { ...s.tunnelError, [projectId]: String(e) } }))
      throw e
    } finally {
      set((s) => ({ tunnelPending: without(s.tunnelPending, projectId) }))
    }
  },

  stopTunnel: async (projectId) => {
    const prev = get().tunnels[projectId]
    set((s) => ({
      tunnels: without(s.tunnels, projectId),
      tunnelPending: { ...s.tunnelPending, [projectId]: "stopping" },
    }))
    try {
      await tunnelApi.stop(projectId)
    } catch (e) {
      if (prev) set((s) => ({ tunnels: { ...s.tunnels, [projectId]: prev } }))
      throw e
    } finally {
      set((s) => ({ tunnelPending: without(s.tunnelPending, projectId) }))
    }
  },

  saveNgrokToken: async (token) => {
    const overview = await tunnelApi.setNgrokToken(token)
    set({ ngrokTokenSaved: overview.ngrokTokenSaved, ngrokInstalled: overview.ngrokInstalled })
  },
}))
