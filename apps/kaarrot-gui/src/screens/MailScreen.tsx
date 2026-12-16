import { useEffect, useMemo, useState } from "react"
import { Trash2, Inbox, RefreshCw, ImageOff, Paperclip } from "lucide-react"
import { toast } from "sonner"
import { Button } from "@/components/ui/button"
import { Tabs, TabsList, TabsTrigger } from "@/components/ui/tabs"
import { ScreenHeader } from "@/components/shell/Panel"
import { useMail, type MailTab } from "@/store/mail"
import { useServices } from "@/store/services"
import { useUI } from "@/store/ui"
import { cn, fmtBytes } from "@/lib/utils"
import { hasRemoteContent, prepareMailHtml } from "@/lib/mailHtml"
import type { MailMessage } from "@/lib/types"

function monoContent(m: MailMessage, tab: MailTab): string {
  if (tab === "plain") return m.text ?? ""
  if (tab === "headers") return m.headers ?? ""
  return m.raw ?? ""
}

export function MailScreen() {
  const messages = useMail((s) => s.messages)
  const selectedId = useMail((s) => s.selectedId)
  const tab = useMail((s) => s.tab)
  const select = useMail((s) => s.select)
  const setTab = useMail((s) => s.setTab)
  const remove = useMail((s) => s.remove)
  const clearAll = useMail((s) => s.clearAll)
  const refresh = useMail((s) => s.refresh)
  const loadError = useMail((s) => s.error)
  const bodyError = useMail((s) => s.bodyError)
  const smtpPort = useServices((s) => s.services.find((x) => x.id === "mailpit")?.port ?? 0)

  const selected = messages.find((m) => m.id === selectedId)

  useEffect(() => {
    if (selected && selected.raw === undefined && bodyError?.id !== selected.id) {
      void select(selected.id)
    }
  }, [selected, bodyError, select])

  const [remoteAllowedFor, setRemoteAllowedFor] = useState<string | null>(null)
  const remoteAllowed = selected !== undefined && remoteAllowedFor === selected.id
  const html = selected?.html
  const remoteReferenced = useMemo(() => (html ? hasRemoteContent(html) : false), [html])
  const previewHtml = useMemo(
    () => (html ? prepareMailHtml(html, remoteAllowed) : ""),
    [html, remoteAllowed],
  )

  const removeOne = (id: string) => {
    void remove(id).catch((e: unknown) => {
      toast.error(`Kaarrot couldn't delete that email: ${String(e)}`)
    })
  }
  const removeAll = () => {
    useUI.getState().openModal({
      kind: "confirm",
      text: `Delete all ${messages.length} captured ${messages.length === 1 ? "email" : "emails"}? This can't be undone.`,
      confirmLabel: "Clear all",
      onConfirm: () => {
        void clearAll().catch((e: unknown) => {
          toast.error(`Kaarrot couldn't clear the inbox: ${String(e)}`)
        })
      },
    })
  }

  return (
    <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
      <div className="flex-none px-[18px] pt-3.5 pb-2.5">
        <ScreenHeader
          title="Mail"
          subtitle={`Local capture${smtpPort ? ` · SMTP :${smtpPort}` : ""}${
            loadError && messages.length === 0 ? "" : ` · ${messages.length} caught`
          }`}
        >
          <Button variant="secondary" onClick={() => void refresh()}>
            <RefreshCw />
            Refresh
          </Button>
          <Button variant="secondary" onClick={removeAll}>
            Clear all
          </Button>
        </ScreenHeader>
      </div>

      <div className="flex min-h-0 flex-1 gap-3 px-[18px] pb-4">
        {/* Left pane: message list */}
        <div className="flex w-80 flex-none flex-col overflow-y-auto overflow-x-hidden rounded-xl border border-border bg-card p-1.5">
          {/* A failed read is not an empty inbox. Whatever was read before
              stays listed below the notice. */}
          {loadError ? (
            <div className="m-1 rounded-lg border border-destructive/40 bg-destructive/10 px-3 py-2.5">
              <p className="text-[12px] font-semibold text-foreground">
                Kaarrot couldn't read the captured mail.
              </p>
              <p className="mt-1 text-[11px] text-muted-foreground">{loadError}</p>
              <Button
                variant="secondary"
                size="sm"
                className="mt-2"
                onClick={() => void refresh()}
              >
                Try again
              </Button>
            </div>
          ) : null}
          {messages.length === 0 ? (
            loadError ? null : (
            <div className="flex flex-1 flex-col items-center justify-center gap-2 px-4 py-10 text-center text-muted-foreground">
              <Inbox className="size-6 opacity-60" />
              <div className="text-[12px]">
                Inbox is empty. Outgoing mail from your projects lands here.
              </div>
            </div>
            )
          ) : (
            <div className="flex flex-col gap-1.5">
              {messages.map((m) => (
                <button
                  key={m.id}
                  onClick={() => void select(m.id)}
                  className={cn(
                    "rounded-lg border px-3 py-2.5 text-left transition-colors",
                    m.id === selectedId
                      ? "border-primary bg-secondary"
                      : "border-border bg-card hover:border-muted-foreground",
                  )}
                >
                  <div className="flex items-baseline gap-2">
                    <span className="min-w-0 flex-1 truncate text-[12px] font-bold text-foreground">
                      {m.subject}
                    </span>
                    <span className="flex-none text-[10px] text-muted-foreground">
                      {m.time}
                    </span>
                  </div>
                  <div className="truncate font-mono text-[11px] text-muted-foreground">
                    {m.from} → {m.to}
                  </div>
                </button>
              ))}
            </div>
          )}
        </div>

        {/* Right pane: preview */}
        <div className="flex min-w-0 flex-1 flex-col overflow-hidden rounded-xl border border-border bg-card">
          {!selected ? (
            <div className="grid flex-1 place-items-center text-[12.5px] text-muted-foreground">
              Select an email to preview it.
            </div>
          ) : (
            <>
              <div className="flex-none border-b border-border px-3.5 py-3">
                <div className="flex items-center gap-2.5">
                  <div className="min-w-0 flex-1 truncate text-[14px] font-bold text-foreground">
                    {selected.subject}
                  </div>
                  <Button
                    variant="ghost"
                    size="icon-sm"
                    onClick={() => removeOne(selected.id)}
                    aria-label="Delete email"
                  >
                    <Trash2 />
                  </Button>
                </div>
                <div className="mt-0.5 text-[11px] text-muted-foreground">
                  From <span className="text-foreground">{selected.from}</span> to{" "}
                  <span className="text-foreground">{selected.to}</span> · {selected.time}
                </div>
                {/* What the message carries besides its body — the engine
                    reports these, and an invoice email without its invoice is
                    the first thing someone testing a shop looks for. */}
                {selected.attachments && selected.attachments.length > 0 ? (
                  <ul className="mt-2 flex flex-wrap gap-1.5" aria-label="Attachments">
                    {selected.attachments.map((a, i) => (
                      <li
                        key={`${a.name}-${i}`}
                        className="flex items-center gap-1.5 rounded-md border border-border bg-secondary px-2 py-0.5 text-[11px]"
                        title={a.type}
                      >
                        <Paperclip className="size-3 text-muted-foreground" />
                        <span className="font-medium text-foreground">{a.name}</span>
                        <span className="text-muted-foreground">{fmtBytes(a.size)}</span>
                      </li>
                    ))}
                  </ul>
                ) : null}
                <div className="mt-2.5">
                  <Tabs value={tab} onValueChange={(v) => setTab(v as MailTab)}>
                    <TabsList variant="line">
                      <TabsTrigger value="html">HTML</TabsTrigger>
                      <TabsTrigger value="plain">Plain text</TabsTrigger>
                      <TabsTrigger value="raw">Raw source</TabsTrigger>
                      <TabsTrigger value="headers">Headers</TabsTrigger>
                    </TabsList>
                  </Tabs>
                </div>
              </div>

              <div className="min-h-0 flex-1 overflow-hidden select-text">
                {selected.raw === undefined ? (
                  bodyError?.id === selected.id ? (
                    <div className="grid h-full place-items-center px-6 text-center">
                      <div>
                        <p className="text-[12.5px] font-semibold text-foreground">
                          Kaarrot couldn't load this email.
                        </p>
                        <p className="mt-1 text-[11.5px] text-muted-foreground">
                          {bodyError.message}
                        </p>
                        <Button
                          variant="secondary"
                          size="sm"
                          className="mt-2.5"
                          onClick={() => void select(selected.id)}
                        >
                          Try again
                        </Button>
                      </div>
                    </div>
                  ) : (
                    <div className="grid h-full place-items-center text-[12.5px] text-muted-foreground">
                      Loading…
                    </div>
                  )
                ) : tab === "html" ? (
                  selected.html ? (
                    <div className="flex h-full flex-col">
                      {remoteReferenced && !remoteAllowed ? (
                        <div className="flex flex-none items-center gap-2 border-b border-border bg-secondary px-3.5 py-2 text-[11.5px] text-muted-foreground">
                          <ImageOff className="size-3.5 shrink-0" />
                          <span className="flex-1">
                            Remote images and content are blocked, so opening this
                            email tells no one it was read.
                          </span>
                          <Button
                            variant="secondary"
                            size="sm"
                            onClick={() => setRemoteAllowedFor(selected.id)}
                          >
                            Load remote content
                          </Button>
                        </div>
                      ) : null}
                      {/* Untrusted email HTML — sandboxed with no scripts / same-origin. */}
                      <iframe
                        title="Email HTML preview"
                        srcDoc={previewHtml}
                        sandbox=""
                        className="min-h-0 w-full flex-1 border-0 bg-white"
                      />
                    </div>
                  ) : (
                    <div className="grid h-full place-items-center text-[12.5px] text-muted-foreground">
                      No HTML part — try Plain text.
                    </div>
                  )
                ) : (
                  <pre className="m-0 h-full overflow-y-auto p-4 font-mono text-[11.5px] leading-[1.7] whitespace-pre-wrap text-foreground">
                    {monoContent(selected, tab)}
                  </pre>
                )}
              </div>
            </>
          )}
        </div>
      </div>
    </div>
  )
}
