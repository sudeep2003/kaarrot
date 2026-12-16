import { useState } from "react"
import { AlertTriangle, PowerOff } from "lucide-react"
import { toast } from "sonner"
import { Button } from "@/components/ui/button"
import { Spinner } from "@/components/ui/spinner"
import { useDaemon } from "@/store/daemon"

export function DaemonBanner() {
  const link = useDaemon((s) => s.link)
  const reconnect = useDaemon((s) => s.reconnect)
  const restart = useDaemon((s) => s.restart)
  const [busy, setBusy] = useState(false)

  if (!link || (link.state === "connected" && link.sameVersion && link.sameBuild)) return null

  const act = (what: string, action: () => Promise<void>) => () => {
    setBusy(true)
    action()
      .catch((e: unknown) => {
        toast.error(`Kaarrot couldn't ${what}: ${String(e)}`)
      })
      .finally(() => setBusy(false))
  }

  return (
    <div
      role="status"
      aria-live="polite"
      className="flex flex-none items-center gap-3 border-b border-warning/40 bg-warning/10 px-4 py-2 text-[12px] text-foreground"
    >
      {link.state === "reconnecting" ? (
        <>
          <Spinner className="size-3.5 text-warning" aria-hidden />
          <span className="font-semibold">
            Reconnecting to Kaarrot's background service…
            {link.attempt > 1 ? ` (attempt ${link.attempt})` : null}
          </span>
          {link.lastError ? (
            <span className="min-w-0 truncate text-muted-foreground" title={link.lastError}>
              {link.lastError}
            </span>
          ) : null}
        </>
      ) : link.state === "stopped" ? (
        <>
          <PowerOff className="size-3.5 shrink-0 text-warning" aria-hidden />
          <span className="min-w-0 flex-1">
            <span className="font-semibold">Kaarrot's background service is stopped</span> — your
            sites and databases are offline until it runs again.
          </span>
          <Button
            size="sm"
            disabled={busy}
            onClick={act("start its background service", reconnect)}
          >
            Start it again
          </Button>
        </>
      ) : (
        <>
          <AlertTriangle className="size-3.5 shrink-0 text-warning" aria-hidden />
          <span className="min-w-0 flex-1">
            <span className="font-semibold">Kaarrot was updated</span>, but its background
            service is still{" "}
            {link.sameVersion
              ? "from another build"
              : link.daemonVersion === "unknown"
                ? "from another version"
                : `version ${link.daemonVersion}`}
            . Restart it to finish the update — the services it runs stop with it.
          </span>
          <Button size="sm" disabled={busy} onClick={act("restart its background service", restart)}>
            {busy ? "Restarting…" : "Restart background service"}
          </Button>
        </>
      )}
    </div>
  )
}
