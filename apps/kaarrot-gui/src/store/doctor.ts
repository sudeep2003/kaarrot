import { create } from "zustand"
import type { Diagnosis } from "@/lib/types"
import { doctor as api } from "@/lib/ipc"

interface DoctorState {
  findings: Diagnosis[]
  checkedAt: Date | null
  runId: number
  loading: boolean
  error: string | null
  hydrated: boolean
  remedy: { key: string; phase: string; cancellable: boolean } | null
  setRemedy: (remedy: DoctorState["remedy"]) => void
  startCancellableRemedy: (key: string, phase: string) => AbortSignal
  cancelRemedy: () => void
  endRemedy: () => void
  hydrate: () => Promise<void>
  run: () => Promise<void>
}

let remedyController: AbortController | null = null

export const useDoctor = create<DoctorState>((set, get) => ({
  findings: [],
  checkedAt: null,
  runId: 0,
  loading: false,
  error: null,
  hydrated: false,
  remedy: null,
  setRemedy: (remedy) => set({ remedy }),
  startCancellableRemedy: (key, phase) => {
    remedyController = new AbortController()
    set({ remedy: { key, phase, cancellable: true } })
    return remedyController.signal
  },
  cancelRemedy: () => remedyController?.abort(),
  endRemedy: () => {
    remedyController = null
    set({ remedy: null })
  },

  hydrate: async () => {
    if (get().hydrated) return
    set({ hydrated: true })
    await get().run()
  },

  run: async () => {
    if (get().loading) return
    set({ loading: true, error: null })
    try {
      const findings = await api.run()
      set((s) => ({
        findings,
        checkedAt: new Date(),
        runId: s.runId + 1,
        loading: false,
      }))
    } catch (e) {
      set({ loading: false, error: String(e), hydrated: false })
    }
  },
}))

export function attentionCount(findings: Diagnosis[]): number {
  return findings.filter((f) => f.severity !== "ok").length
}
