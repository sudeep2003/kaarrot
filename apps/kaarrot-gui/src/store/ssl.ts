import { create } from "zustand"
import type { SslCert } from "@/lib/types"
import { ssl as api } from "@/lib/ipc"

interface SslState {
  rootCaTrusted: boolean | null
  certs: SslCert[]
  loading: boolean
  error: string | null
  hydrated: boolean
  hydrate: () => Promise<void>
  trustRootCa: () => Promise<void>
  renew: (host: string) => Promise<void>
  renewAll: () => Promise<void>
}

export const useSsl = create<SslState>((set, get) => ({
  rootCaTrusted: null,
  certs: [],
  loading: false,
  error: null,
  hydrated: false,

  hydrate: async () => {
    if (get().hydrated) return
    set({ hydrated: true, loading: true, error: null })
    try {
      const [certs, rootCaTrusted] = await Promise.all([api.certs(), api.rootCaTrusted()])
      set({ certs, rootCaTrusted, loading: false })
    } catch (e) {
      set({ loading: false, error: String(e), hydrated: false })
    }
  },

  trustRootCa: async () => {
    await api.trustRootCa()
    set({ rootCaTrusted: true })
  },

  renew: async (host) => {
    try {
      const updated = await api.renew(host)
      set((s) => ({ certs: s.certs.map((c) => (c.host === host ? updated : c)) }))
    } catch { /* nothing to do */ }
  },

  renewAll: async () => {
    const hosts = get().certs.map((c) => c.host)
    await Promise.all(hosts.map((h) => get().renew(h)))
  },
}))
