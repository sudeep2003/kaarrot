import { create } from "zustand"
import type { MailMessage } from "@/lib/types"
import { mail as api, subscribeMailEvents } from "@/lib/ipc"

let watchingMail = false

export type MailTab = "html" | "plain" | "raw" | "headers"

interface MailState {
  messages: MailMessage[]
  selectedId: string | null
  tab: MailTab
  error: string | null
  bodyError: { id: string; message: string } | null
  hydrated: boolean
  hydrate: () => Promise<void>
  refresh: () => Promise<void>
  select: (id: string) => Promise<void>
  setTab: (t: MailTab) => void
  remove: (id: string) => Promise<void>
  clearAll: () => Promise<void>
}

export const useMail = create<MailState>((set, get) => ({
  messages: [],
  selectedId: null,
  tab: "html",
  error: null,
  bodyError: null,
  hydrated: false,

  hydrate: async () => {
    if (!watchingMail) {
      watchingMail = true
      void subscribeMailEvents({
        received: () => void get().refresh(),
      }).catch(() => {
        watchingMail = false
      })
    }
    if (get().hydrated) return
    set({ hydrated: true })
    await get().refresh()
  },

  refresh: async () => {
    try {
      const listed = await api.list()
      set((s) => {
        const had = new Map(s.messages.map((m) => [m.id, m]))
        const messages = listed.map((m) => {
          const old = had.get(m.id)
          return old?.raw !== undefined
            ? {
                ...m,
                html: old.html,
                text: old.text,
                raw: old.raw,
                headers: old.headers,
                attachments: old.attachments,
              }
            : m
        })
        return {
          messages,
          error: null,
          selectedId: messages.some((m) => m.id === s.selectedId)
            ? s.selectedId
            : (messages[0]?.id ?? null),
        }
      })
    } catch (e) {
      set({ error: String(e) })
    }
  },

  select: async (id) => {
    set({ selectedId: id })
    const msg = get().messages.find((m) => m.id === id)
    if (!msg || msg.raw !== undefined) return
    set((s) => (s.bodyError?.id === id ? { bodyError: null } : {}))
    try {
      const [detail, raw] = await Promise.all([api.detail(id), api.raw(id)])
      const headers = raw.split(/\r?\n\r?\n/)[0] ?? ""
      set((s) => ({
        messages: s.messages.map((m) =>
          m.id === id
            ? { ...m, html: detail.html, text: detail.text, raw, headers, attachments: detail.attachments }
            : m,
        ),
      }))
    } catch (e) {
      set({ bodyError: { id, message: String(e) } })
    }
  },

  setTab: (tab) => set({ tab }),

  remove: async (id) => {
    const prevMessages = get().messages
    const prevSelected = get().selectedId
    set((s) => {
      const messages = s.messages.filter((m) => m.id !== id)
      return {
        messages,
        selectedId: s.selectedId === id ? (messages[0]?.id ?? null) : s.selectedId,
      }
    })
    try {
      await api.remove(id)
    } catch (e) {
      set({ messages: prevMessages, selectedId: prevSelected })
      throw e
    }
  },

  clearAll: async () => {
    const prevMessages = get().messages
    const prevSelected = get().selectedId
    set({ messages: [], selectedId: null })
    try {
      await api.clearAll()
    } catch (e) {
      set({ messages: prevMessages, selectedId: prevSelected })
      throw e
    }
  },
}))
