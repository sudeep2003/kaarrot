import { create } from "zustand"
import { daemon as api, subscribeDaemonLink, type DaemonLink } from "@/lib/ipc"
import { eventGate } from "@/lib/eventGate"

interface DaemonState {
  link: DaemonLink | null
  hydrated: boolean
  hydrate: () => Promise<void>
  reconnect: () => Promise<void>
  restart: () => Promise<void>
}

function isDown(link: DaemonLink | null): boolean {
  return link?.state === "reconnecting" || link?.state === "stopped"
}

export const useDaemon = create<DaemonState>((set, get) => ({
  link: null,
  hydrated: false,

  hydrate: async () => {
    if (get().hydrated) return
    set({ hydrated: true })
    const gate = eventGate()
    let unlisten: (() => void) | undefined
    try {
      unlisten = await subscribeDaemonLink((link) =>
        gate.run(() => {
          const wasDown = isDown(get().link)
          set({ link })
          if (wasDown && link.state === "connected") window.location.reload()
        }),
      )
      set({ link: await api.link() })
      gate.open()
    } catch {
      unlisten?.()
      set({ hydrated: false })
    }
  },

  reconnect: async () => {
    await api.reconnect()
  },
  restart: async () => {
    await api.restart()
  },
}))
