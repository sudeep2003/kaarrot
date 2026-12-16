import { create } from "zustand"

import { dumps as dumpsApi, jobs, subscribeXdebugEvents, xdebug as xdebugApi } from "@/lib/ipc"
import type { DumpEvent, DumpsInfo } from "@/lib/ipc"
import { eventGate } from "@/lib/eventGate"
import { runJob } from "@/lib/jobs"

export const XDEBUG_MANAGED = {
  modes: ["develop", "debug"],
  clientHost: "127.0.0.1",
  clientPort: "9003",
} as const

const POLL_MS = 1200

const MAX_ROWS = 1000

export interface RequestSummary {
  method: string
  uri: string
  status: number | null
  durationMs: number | null
  memoryPeakKb: number | null
}

export interface DumpGroup {
  requestId: string
  site: string
  tsMs: number
  summary: RequestSummary | null
  events: DumpEvent[]
}

function isRecord(v: unknown): v is Record<string, unknown> {
  return typeof v === "object" && v !== null && !Array.isArray(v)
}

function asString(v: unknown): string {
  return typeof v === "string" ? v : ""
}

function asNumber(v: unknown): number | null {
  return typeof v === "number" && Number.isFinite(v) ? v : null
}

function toSummary(payload: unknown): RequestSummary | null {
  if (!isRecord(payload)) return null
  return {
    method: asString(payload.method),
    uri: asString(payload.uri),
    status: asNumber(payload.status),
    durationMs: asNumber(payload.duration_ms),
    memoryPeakKb: asNumber(payload.memory_peak_kb),
  }
}

export function groupByRequest(events: DumpEvent[]): DumpGroup[] {
  const groups = new Map<string, DumpGroup>()
  for (const event of events) {
    const key = event.requestId || `#${event.id}`
    let group = groups.get(key)
    if (!group) {
      group = {
        requestId: key,
        site: event.site,
        tsMs: event.tsMs,
        summary: null,
        events: [],
      }
      groups.set(key, group)
    }
    group.events.push(event)
    if (event.tsMs > group.tsMs) group.tsMs = event.tsMs
    if (!group.site && event.site) group.site = event.site
    if (event.category === "request") group.summary = toSummary(event.payload)
  }
  return [...groups.values()]
    .map((g) => ({ ...g, events: [...g.events].sort((a, b) => a.id - b.id) }))
    .sort((a, b) => b.tsMs - a.tsMs || b.events.length - a.events.length)
}

interface DebugState {
  xdebugEnabled: boolean
  xdebugMissingFor: string[]
  xdebugPending: boolean
  xdebugTarget: boolean | null
  xdebugPhase: string | null
  loading: boolean
  error: string | null
  hydrated: boolean
  hydrate: () => Promise<void>
  toggleXdebug: () => Promise<void>

  capture: DumpsInfo | null
  events: DumpEvent[]
  cursor: number
  dumpsLoading: boolean
  dumpsError: string | null
  capturePending: boolean

  startCapturePolling: () => void
  stopCapturePolling: () => void
  toggleCapture: () => Promise<void>
  clearDumps: () => Promise<void>
}

let pollTimer: ReturnType<typeof setInterval> | null = null
let pollSubscribers = 0

let polling = false

function mergeById(kept: DumpEvent[], incoming: DumpEvent[]): DumpEvent[] {
  const byId = new Map<number, DumpEvent>()
  for (const e of kept) byId.set(e.id, e)
  for (const e of incoming) byId.set(e.id, e)
  return [...byId.values()]
}

export const useDebug = create<DebugState>((set, get) => ({
  xdebugEnabled: false,
  xdebugMissingFor: [],
  xdebugPending: false,
  xdebugTarget: null,
  xdebugPhase: null,
  loading: false,
  error: null,
  hydrated: false,

  capture: null,
  events: [],
  cursor: 0,
  dumpsLoading: false,
  dumpsError: null,
  capturePending: false,

  hydrate: async () => {
    if (get().hydrated) return
    set({ hydrated: true, loading: true, error: null })
    const gate = eventGate()
    let unlisten: (() => void) | undefined
    try {
      unlisten = await subscribeXdebugEvents({
        changed: (info) =>
          gate.run(() =>
            set({
              xdebugEnabled: info.enabled,
              xdebugMissingFor: info.enabled ? info.unavailableFor : [],
            }),
          ),
      })
      const xdebugEnabled = await xdebugApi.get()
      set({ xdebugEnabled, loading: false })
      gate.open()
    } catch (e) {
      unlisten?.()
      set({ loading: false, error: String(e), hydrated: false })
    }
  },

  toggleXdebug: async () => {
    if (get().xdebugPending) return
    const next = !get().xdebugEnabled
    set({
      xdebugPending: true,
      xdebugTarget: next,
      xdebugPhase: next ? "Installing Xdebug" : "Turning Xdebug off",
      error: null,
    })
    try {
      const result = await runJob(() => jobs.setXdebug(next), {
        onProgress: (p) => {
          if (p.phase) set({ xdebugPhase: p.phase })
        },
      })
      if (result.state !== "succeeded") {
        set({ error: result.error ?? "the Xdebug change did not finish" })
      }
    } catch (e) {
      set({ error: String(e) })
    }
    try {
      set({ xdebugEnabled: await xdebugApi.get() })
    } catch { /* nothing to do */ }
    set({ xdebugPending: false, xdebugTarget: null, xdebugPhase: null })
  },

  startCapturePolling: () => {
    pollSubscribers += 1
    if (pollTimer !== null) return

    if (get().capture === null) set({ dumpsLoading: true })

    const tick = async () => {
      if (polling) return
      polling = true
      try {
        const [status, page] = await Promise.all([
          dumpsApi.status(),
          dumpsApi.list(get().cursor),
        ])

        const removed = new Set(page.removedIds)
        const kept = get().events.filter(
          (e) => e.id >= page.minLiveId && !removed.has(e.id),
        )
        const merged = mergeById(kept, page.events)
        set({
          capture: status,
          events:
            merged.length > MAX_ROWS ? merged.slice(merged.length - MAX_ROWS) : merged,
          cursor: page.latestId,
          dumpsLoading: false,
          dumpsError: null,
        })
      } catch (e) {
        set({ dumpsLoading: false, dumpsError: String(e) })
      } finally {
        polling = false
      }
    }

    void tick()
    pollTimer = setInterval(() => void tick(), POLL_MS)
  },

  stopCapturePolling: () => {
    pollSubscribers = Math.max(0, pollSubscribers - 1)
    if (pollSubscribers > 0 || pollTimer === null) return
    clearInterval(pollTimer)
    pollTimer = null
  },

  toggleCapture: async () => {
    const current = get().capture
    if (current === null || get().capturePending) return
    set({ capturePending: true, dumpsError: null })
    try {
      const capture = await dumpsApi.setCapture(!current.enabled)
      set({ capture, capturePending: false })
    } catch (e) {
      set({ capturePending: false, dumpsError: String(e) })
    }
  },

  clearDumps: async () => {
    try {
      await dumpsApi.clear()
      set({ events: [], dumpsError: null })
    } catch (e) {
      set({ dumpsError: String(e) })
    }
  },
}))
