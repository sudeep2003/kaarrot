import { useState } from "react"
import { Lock, RotateCw, ShieldCheck } from "lucide-react"
import { toast } from "sonner"

import { Button } from "@/components/ui/button"
import { Badge } from "@/components/ui/badge"
import { Skeleton } from "@/components/ui/skeleton"
import { Panel, ScreenHeader } from "@/components/shell/Panel"
import { useSsl } from "@/store/ssl"
import { useUI } from "@/store/ui"
import { ssl as sslApi } from "@/lib/ipc"
import { cn } from "@/lib/utils"
import type { CertState, SslCert } from "@/lib/types"

const lockColor: Record<CertState, string> = {
  valid: "text-success",
  expiring: "text-warning",
  expired: "text-destructive",
}

const badgeTone: Record<CertState, string> = {
  valid: "bg-success/10 text-success",
  expiring: "bg-warning/10 text-warning",
  expired: "bg-destructive/10 text-destructive",
}

function capitalize(s: string) {
  return s.charAt(0).toUpperCase() + s.slice(1)
}

export function SslScreen() {
  const rootCaTrusted = useSsl((s) => s.rootCaTrusted)
  const trustCa = useSsl((s) => s.trustRootCa)
  const certs = useSsl((s) => s.certs)
  const loading = useSsl((s) => s.loading)
  const loadError = useSsl((s) => s.error)
  const hydrate = useSsl((s) => s.hydrate)
  const openModal = useUI((s) => s.openModal)

  const [busy, setBusy] = useState<string | null>(null)

  const renewHosts = async (hosts: string[], scope: string) => {
    if (hosts.length === 0) return
    setBusy(scope)
    const results = await Promise.allSettled(hosts.map((h) => sslApi.renew(h)))
    const renewed: SslCert[] = []
    const failures: string[] = []
    results.forEach((r, i) => {
      if (r.status === "fulfilled") renewed.push(r.value)
      else failures.push(`${hosts[i] ?? "unknown host"} — ${String(r.reason)}`)
    })
    if (renewed.length > 0) {
      useSsl.setState((s) => ({
        certs: s.certs.map((c) => renewed.find((n) => n.host === c.host) ?? c),
      }))
    }
    setBusy(null)

    if (failures.length === 0) {
      toast.success(
        renewed.length === 1
          ? `Renewed the certificate for ${renewed[0]?.host}`
          : `Renewed ${renewed.length} certificates`,
      )
    } else if (renewed.length === 0) {
      toast.error(
        `Couldn't renew ${failures.length === 1 ? failures[0] : `${failures.length} certificates. First: ${failures[0]}`}. Check that the local certificate authority is trusted, then try again.`,
      )
    } else {
      toast.warning(
        `Renewed ${renewed.length} of ${renewed.length + failures.length}. Failed: ${failures[0]}${
          failures.length > 1 ? ` (and ${failures.length - 1} more)` : ""
        }`,
      )
    }
  }

  const trustRootCa = async () => {
    setBusy("root")
    try {
      await trustCa()
      toast.success("Kaarrot's certificate is trusted — your .test sites are now valid HTTPS")
    } catch (e) {
      toast.error(
        `Couldn't trust Kaarrot's certificate: ${String(e)} — approve the Windows administrator prompt, then try again.`,
      )
    } finally {
      setBusy(null)
    }
  }

  return (
    <div className="min-h-0 flex-1 overflow-y-auto px-[18px] py-3.5">
      <div className="mb-3">
        <ScreenHeader title="SSL">
          <Button
            variant="default"
            disabled={certs.length === 0 || busy !== null}
            onClick={() => void renewHosts(certs.map((c) => c.host), "all")}
          >
            <RotateCw />
            {busy === "all" ? "Renewing…" : "Renew all"}
          </Button>
        </ScreenHeader>
      </div>

      <div className="flex flex-col gap-3">
        {/* A load failure is reported before anything else on the screen: the
            two panels below describe the machine's certificate state, and both
            would otherwise read as measurements of a machine nobody asked. */}
        {loadError ? (
          <div className="rounded-xl border border-destructive/40 bg-destructive/10 px-3.5 py-3">
            <p className="text-[12.5px] font-semibold text-foreground">
              Kaarrot couldn't read your certificates.
            </p>
            <p className="mt-1 text-[11.5px] text-muted-foreground">{loadError}</p>
            <Button
              variant="secondary"
              size="sm"
              className="mt-2.5"
              onClick={() => void hydrate()}
            >
              Try again
            </Button>
          </div>
        ) : null}

        {/* The status and the action that changes it sit together — this row is
            the only place the root CA is trusted from, so a second button in
            the header can't disagree with the dot. */}
        <Panel className="flex items-center gap-3">
          <span
            className={cn(
              "size-[9px] shrink-0 rounded-full",
              rootCaTrusted === true
                ? "bg-success"
                : rootCaTrusted === false
                  ? "bg-warning"
                  : "bg-border",
            )}
          />
          <div className="min-w-0 flex-1">
            <span className="text-[13px] font-bold">Local certificate authority</span>{" "}
            <span className="text-[11px] text-muted-foreground">
              {rootCaTrusted === true
                ? "trusted by this computer"
                : rootCaTrusted === false
                  ? "not trusted yet — browsers will warn on https://"
                  : loading
                    ? "checking…"
                    : "trust state unknown — Kaarrot couldn't read the certificate store"}
            </span>
            {rootCaTrusted === false ? (
              <p className="mt-0.5 text-[10.5px] leading-relaxed text-muted-foreground">
                HTTPS works either way. Trusting removes the browser warning: Windows
                asks for administrator approval once, and Kaarrot's certificate never
                leaves this computer.
              </p>
            ) : null}
          </div>
          <Button
            variant="secondary"
            size="sm"
            disabled={rootCaTrusted === true || busy !== null}
            onClick={() => void trustRootCa()}
          >
            <ShieldCheck />
            {rootCaTrusted === true ? "Trusted" : busy === "root" ? "Trusting…" : "Trust"}
          </Button>
        </Panel>

        <Panel className="flex flex-col gap-2">
          {loading && certs.length === 0 ? (
            <div className="flex flex-col gap-1.5" aria-busy>
              <Skeleton className="h-9 rounded-lg" />
              <Skeleton className="h-9 rounded-lg" />
            </div>
          ) : certs.length === 0 && loadError ? (
            <div className="rounded-lg border border-dashed border-border px-3.5 py-3">
              <p className="text-[12.5px] font-semibold text-foreground/70">
                Certificate list unavailable
              </p>
              <p className="mt-1.5 text-[11.5px] leading-relaxed text-muted-foreground">
                This is not an empty list — Kaarrot couldn't read one. Retry
                above to find out what you actually have.
              </p>
            </div>
          ) : certs.length === 0 ? (
            <div className="rounded-lg border border-dashed border-border px-3.5 py-3">
              <p className="text-[12.5px] font-semibold text-foreground/70">
                No certificates yet
              </p>
              <p className="mt-1.5 text-[11.5px] leading-relaxed text-muted-foreground">
                Kaarrot issues one automatically when you create a project with
                SSL turned on.
              </p>
            </div>
          ) : (
            certs.map((c) => (
              <div key={c.host} className="flex items-center gap-3">
                <Lock
                  className={cn("size-[15px] shrink-0", lockColor[c.state])}
                  aria-hidden
                />
                <div className="w-48 shrink-0">
                  <div className="truncate text-[12.5px] font-bold">{c.name}</div>
                  <div className="truncate font-mono text-[11px] text-muted-foreground">
                    {c.host}
                  </div>
                </div>
                <div className="flex-1" />
                <Badge className={cn("rounded", badgeTone[c.state])}>
                  {capitalize(c.state)}
                </Badge>
                <span className="whitespace-nowrap text-[11px] text-muted-foreground">
                  exp {c.expiry}
                </span>
                <Button
                  variant="secondary"
                  size="sm"
                  onClick={() => openModal({ kind: "certViewer", host: c.host })}
                >
                  Details
                </Button>
                <Button
                  variant={c.state === "expired" ? "destructive" : "default"}
                  size="sm"
                  disabled={busy !== null}
                  onClick={() => void renewHosts([c.host], c.host)}
                >
                  {busy === c.host
                    ? "Working…"
                    : c.state === "expired"
                      ? "Generate"
                      : "Renew"}
                </Button>
              </div>
            ))
          )}
        </Panel>
      </div>
    </div>
  )
}
