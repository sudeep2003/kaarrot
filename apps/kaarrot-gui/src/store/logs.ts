import { create } from "zustand"
import { persist } from "zustand/middleware"
import type { LogLevel, LogLine } from "@/lib/types"
import { LOG_LEVELS, levelRank } from "@/lib/types"
import { diagnostics, services as servicesApi, subscribeServiceEvents } from "@/lib/ipc"

const MAX_LINES = 1000

interface LogsState {
  lines: LogLine[]
  sources: string[]
  filters: Record<string, boolean>
  minLevel: LogLevel
  paused: boolean
  hydrated: boolean

  logDir: string | null
  logDirLoading: boolean
  logDirError: string | null

  hydrate: () => Promise<void>
  toggleFilter: (src: string) => void
  setMinLevel: (level: LogLevel) => void
  togglePause: () => void
  clear: () => void
  loadLogDir: () => Promise<void>
  openLogDir: () => Promise<void>
}

function addSources(
  state: Pick<LogsState, "sources" | "filters">,
  ids: string[],
): Pick<LogsState, "sources" | "filters"> {
  const fresh = ids.filter((id) => id && !state.sources.includes(id))
  if (fresh.length === 0) return { sources: state.sources, filters: state.filters }
  return {
    sources: [...state.sources, ...fresh],
    filters: { ...Object.fromEntries(fresh.map((id) => [id, true])), ...state.filters },
  }
}

export const useLogs = create<LogsState>()(
  persist(
    (set, get) => ({
      lines: [],
      sources: [],
      filters: {},
      minLevel: "DEBUG",
      paused: false,
      hydrated: false,

      logDir: null,
      logDirLoading: false,
      logDirError: null,

      hydrate: async () => {
        if (get().hydrated) return
        set({ hydrated: true })

        await subscribeServiceEvents({
          log: (line) => {
            if (get().paused) return
            set((s) => ({
              ...addSources(s, [line.svc]),
              lines: [...s.lines, line].slice(-MAX_LINES),
            }))
          },
        })

        try {
          const ids = (await servicesApi.status()).map((x) => x.id)
          set((s) => addSources(s, ids))
        } catch { /* nothing to do */ }
      },

      toggleFilter: (src) =>
        set((s) => ({ filters: { ...s.filters, [src]: !s.filters[src] } })),
      setMinLevel: (minLevel) => set({ minLevel }),
      togglePause: () => set((s) => ({ paused: !s.paused })),
      clear: () => set({ lines: [] }),

      loadLogDir: async () => {
        if (get().logDir || get().logDirLoading) return
        set({ logDirLoading: true, logDirError: null })
        try {
          set({ logDir: await diagnostics.logDir(), logDirLoading: false })
        } catch (e) {
          set({ logDirLoading: false, logDirError: String(e) })
        }
      },

      openLogDir: async () => {
        const dir = get().logDir
        if (!dir) return
        try {
          await diagnostics.openPath(dir)
        } catch (e) {
          set({ logDirError: String(e) })
        }
      },
    }),
    {
      name: "kaarrot.logs.view",
      partialize: (s) => ({ filters: s.filters, minLevel: s.minLevel }),
      merge: (saved, current) => {
        const s = (saved ?? {}) as { filters?: unknown; minLevel?: unknown }
        const filters =
          typeof s.filters === "object" && s.filters !== null && !Array.isArray(s.filters)
            ? Object.fromEntries(
                Object.entries(s.filters).filter(([, on]) => typeof on === "boolean"),
              )
            : current.filters
        const minLevel = LOG_LEVELS.find((l) => l === s.minLevel) ?? current.minLevel
        return { ...current, filters, minLevel }
      },
    },
  ),
)

export function visibleLines(
  lines: LogLine[],
  filters: Record<string, boolean>,
  minLevel: LogLevel,
): LogLine[] {
  const floor = levelRank(minLevel)
  return lines.filter((l) => filters[l.svc] !== false && levelRank(l.level) >= floor)
}
