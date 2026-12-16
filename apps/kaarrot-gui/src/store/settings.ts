import { create } from "zustand"
import type { AppSettings, BundledBinary } from "@/lib/types"
import { settings as api, binaries as binApi, meta, subscribeBinaryEvents } from "@/lib/ipc"
import { eventGate } from "@/lib/eventGate"
import { useUI } from "@/store/ui"

let binaryEventsBound = false

const SETTING_KEYS: Partial<Record<keyof AppSettings, string>> = {
  bootOnStartup: "boot_on_startup",
  notifications: "notifications",
  autoUpdate: "auto_update",
  crashGuard: "crash_guard",
  theme: "theme",
}

const DEFAULTS: AppSettings = {
  theme: "dark",
  bootOnStartup: true,
  notifications: true,
  autoUpdate: true,
  crashGuard: true,
}

interface SettingsState extends AppSettings {
  binaries: BundledBinary[]
  binariesLoading: boolean
  binariesError: string | null
  version: string | null
  hydrated: boolean
  hydrate: () => Promise<void>
  refreshBinaries: () => Promise<void>
  removeBinary: (id: string) => Promise<void>
  set: <K extends keyof AppSettings>(key: K, value: AppSettings[K]) => void
}

export const useSettings = create<SettingsState>((set, get) => ({
  ...DEFAULTS,
  binaries: [],
  binariesLoading: false,
  binariesError: null,
  version: null,
  hydrated: false,

  hydrate: async () => {
    if (get().hydrated) return
    set({ hydrated: true, binariesLoading: true, binariesError: null })

    const gate = eventGate()
    if (!binaryEventsBound) {
      binaryEventsBound = true
      try {
        await subscribeBinaryEvents({
          installed: () => gate.run(() => void get().refreshBinaries()),
          removed: () => gate.run(() => void get().refreshBinaries()),
        })
      } catch {
        binaryEventsBound = false
      }
    }

    const [toggles, bins, version] = await Promise.allSettled([
      Promise.all([
        api.get(SETTING_KEYS.bootOnStartup ?? ""),
        api.get(SETTING_KEYS.notifications ?? ""),
        api.get(SETTING_KEYS.autoUpdate ?? ""),
        api.get(SETTING_KEYS.crashGuard ?? ""),
        api.get(SETTING_KEYS.theme ?? ""),
      ]),
      binApi.installed(),
      meta.version(),
    ])

    if (toggles.status === "fulfilled") {
      const [boot, notif, auto, crash, theme] = toggles.value
      const patch: Partial<AppSettings> = {}
      if (boot !== null) patch.bootOnStartup = boot === "true"
      if (notif !== null) patch.notifications = notif === "true"
      if (auto !== null) patch.autoUpdate = auto === "true"
      if (crash !== null) patch.crashGuard = crash === "true"
      if (theme === "dark" || theme === "light") {
        patch.theme = theme
        useUI.getState().setTheme(theme)
      }
      set(patch)
    }

    set(
      bins.status === "fulfilled"
        ? { binaries: bins.value, binariesLoading: false, binariesError: null }
        : { binaries: [], binariesLoading: false, binariesError: String(bins.reason) },
    )

    if (version.status === "fulfilled") set({ version: version.value })

    gate.open()
  },

  refreshBinaries: async () => {
    set({ binariesLoading: true })
    try {
      set({ binaries: await binApi.installed(), binariesLoading: false, binariesError: null })
    } catch (e) {
      set({ binariesLoading: false, binariesError: String(e) })
    }
  },

  removeBinary: async (id) => {
    const prev = get().binaries
    set({ binaries: prev.filter((b) => b.id !== id) })
    try {
      await binApi.remove(id)
    } catch (e) {
      set({ binaries: prev })
      throw e
    }
  },

  set: (key, value) => {
    set({ [key]: value } as Partial<SettingsState>)
    const daemonKey = SETTING_KEYS[key]
    if (daemonKey) void api.set(daemonKey, String(value))
  },
}))
