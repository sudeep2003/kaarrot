import { create } from "zustand"
import { toast } from "sonner"
import type { Theme, ViewId } from "@/lib/types"
import { settings as settingsApi } from "@/lib/ipc"
import { NAV_ITEMS } from "@/lib/nav"

export type ModalKind =
  | { kind: "newProject" }
  | { kind: "certViewer"; host: string }
  | { kind: "configEditor"; service: string }
  | {
      kind: "confirm"
      text: string
      confirmLabel: string
      onConfirm: () => void
    }
  | null

const VIEW_KEY = "kaarrot.view"

function savedView(): ViewId {
  try {
    const saved = sessionStorage.getItem(VIEW_KEY)
    return NAV_ITEMS.find((item) => item.id === saved)?.id ?? "overview"
  } catch {
    return "overview"
  }
}

function saveView(view: ViewId) {
  try {
    sessionStorage.setItem(VIEW_KEY, view)
  } catch { /* nothing to do */ }
}

function applyTheme(theme: Theme) {
  if (typeof document !== "undefined") {
    document.documentElement.classList.toggle("dark", theme === "dark")
  }
}

interface UIState {
  view: ViewId
  setView: (v: ViewId) => void

  theme: Theme
  setTheme: (t: Theme) => void
  toggleTheme: () => void

  paletteOpen: boolean
  setPaletteOpen: (b: boolean) => void

  trayOpen: boolean
  setTrayOpen: (b: boolean) => void

  firstRunOpen: boolean
  setFirstRunOpen: (b: boolean) => void

  modal: ModalKind
  openModal: (m: ModalKind) => void
  closeModal: () => void

  drawerProjectId: string | null
  openDrawer: (id: string) => void
  closeDrawer: () => void
}

export const useUI = create<UIState>((set, get) => ({
  view: savedView(),
  setView: (view) => {
    saveView(view)
    set({ view })
  },

  theme: "dark",
  setTheme: (theme) => {
    applyTheme(theme)
    set({ theme })
  },
  toggleTheme: () => {
    const next: Theme = get().theme === "dark" ? "light" : "dark"
    applyTheme(next)
    set({ theme: next })
    settingsApi.set("theme", next).catch((e: unknown) => {
      toast.error(`Couldn't save the theme: ${String(e)} — Kaarrot will open in the old one next time.`)
    })
  },

  paletteOpen: false,
  setPaletteOpen: (paletteOpen) => set({ paletteOpen }),

  trayOpen: false,
  setTrayOpen: (trayOpen) => set({ trayOpen }),

  firstRunOpen: false,
  setFirstRunOpen: (firstRunOpen) => set({ firstRunOpen }),

  modal: null,
  openModal: (modal) => set({ modal }),
  closeModal: () => set({ modal: null }),

  drawerProjectId: null,
  openDrawer: (drawerProjectId) => set({ drawerProjectId }),
  closeDrawer: () => set({ drawerProjectId: null }),
}))
