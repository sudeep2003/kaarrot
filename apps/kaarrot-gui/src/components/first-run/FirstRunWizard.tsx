import { useCallback, useEffect, useMemo, useRef, useState } from "react"
import { Package, ShieldCheck, Zap, Check, X, Ban, Minus } from "lucide-react"
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
  DialogDescription,
  DialogFooter,
} from "@/components/ui/dialog"
import { Button } from "@/components/ui/button"
import { Switch } from "@/components/ui/switch"
import { Skeleton } from "@/components/ui/skeleton"
import { Spinner } from "@/components/ui/spinner"
import { Progress } from "@/components/ui/progress"
import { useUI } from "@/store/ui"
import { useSettings } from "@/store/settings"
import { useSsl } from "@/store/ssl"
import { toast } from "sonner"
import {
  jobs,
  subscribeBinaryEvents,
  type AvailableBinary,
  type BinaryDownloadProgress,
  binaries,
} from "@/lib/ipc"
import { appendLog, runJob } from "@/lib/jobs"
import {
  defaultSelection,
  installedIds,
  shouldOfferWizard,
  WIZARD_OFFERED_KEY,
} from "@/lib/firstRun"
import { cn } from "@/lib/utils"
import { KaarrotMark } from "@/components/shell/KaarrotMark"

const ROLE: Record<string, string> = {
  apache: "Primary web server",
  nginx: "Secondary web server",
  mysql: "Database",
  mariadb: "Database, beside MySQL (port 3307)",
  postgres: "PostgreSQL database",
  redis: "Cache",
  phpmyadmin: "Database UI in the browser",
}

function TrustHttpsOffer() {
  const trusted = useSsl((s) => s.rootCaTrusted)
  const trust = useSsl((s) => s.trustRootCa)
  const [busy, setBusy] = useState(false)

  if (trusted !== false) return null

  const onTrust = async () => {
    setBusy(true)
    try {
      await trust()
      toast.success("Kaarrot's certificate is trusted — your .test sites are now valid HTTPS")
    } catch (e) {
      toast.error(
        `Couldn't trust Kaarrot's certificate: ${String(e)} — you can do it later from the SSL screen.`,
      )
    } finally {
      setBusy(false)
    }
  }

  return (
    <div className="flex items-center gap-3 rounded-lg border border-border bg-secondary px-3 py-2.5">
      <ShieldCheck className="size-5 shrink-0 text-primary" />
      <div className="min-w-0 flex-1">
        <div className="text-[12.5px] font-semibold">Trust Kaarrot for HTTPS</div>
        <div className="mt-0.5 text-[11px] leading-relaxed text-muted-foreground">
          Lets your browser open https:// on your .test sites without a warning. Windows
          asks for administrator approval once. You can also do this later from the SSL
          screen.
        </div>
      </div>
      <Button variant="secondary" size="sm" disabled={busy} onClick={() => void onTrust()}>
        {busy ? <Spinner /> : <ShieldCheck />}
        {busy ? "Waiting for Windows…" : "Trust"}
      </Button>
    </div>
  )
}

function roleOf(name: string): string {
  if (name.startsWith("php-")) return "PHP runtime"
  if (name.startsWith("node-")) return "Node.js runtime"
  return ROLE[name] ?? ""
}

const HIGHLIGHTS = [
  {
    icon: Package,
    title: "Isolated binaries",
    desc: "Kept under Kaarrot — nothing is installed system-wide",
  },
  {
    icon: ShieldCheck,
    title: "Verified downloads",
    desc: "Every archive checked against a pinned SHA-256",
  },
  {
    icon: Zap,
    title: "Windows-native",
    desc: "Built for Windows first; macOS and Linux are planned",
  },
]

type InstallState =
  | "queued"
  | "installing"
  | "done"
  | "failed"
  | "cancelled"
  | "skipped"

interface InstallRow {
  state: InstallState
  detail?: string
  phase?: string
}

const LOG_LIMIT = 300

export function FirstRunWizard() {
  const open = useUI((s) => s.firstRunOpen)
  const setOpen = useUI((s) => s.setFirstRunOpen)
  const refreshBinaries = useSettings((s) => s.refreshBinaries)
  const installedBinaries = useSettings((s) => s.binaries)
  const settingsHydrated = useSettings((s) => s.hydrated)
  const binariesLoading = useSettings((s) => s.binariesLoading)
  const binariesError = useSettings((s) => s.binariesError)
  const installed = useMemo(() => installedIds(installedBinaries), [installedBinaries])

  useEffect(() => {
    const state = {
      hydrated: settingsHydrated,
      binaries: installedBinaries,
      binariesLoading,
      binariesError,
    }
    if (!shouldOfferWizard(state, localStorage.getItem(WIZARD_OFFERED_KEY) !== null)) return
    localStorage.setItem(WIZARD_OFFERED_KEY, "1")
    setOpen(true)
  }, [settingsHydrated, installedBinaries, binariesLoading, binariesError, setOpen])

  const [step, setStep] = useState(1)
  const [catalogue, setCatalogue] = useState<AvailableBinary[] | null>(null)
  const [catalogueError, setCatalogueError] = useState<string | null>(null)
  const [picked, setPicked] = useState<Record<string, boolean>>({})
  const [progress, setProgress] = useState<Record<string, InstallRow>>({})
  const [running, setRunning] = useState(false)
  const [cancelling, setCancelling] = useState(false)
  const [log, setLog] = useState<string[]>([])
  const [downloads, setDownloads] = useState<Record<string, BinaryDownloadProgress>>({})
  const abortRef = useRef<AbortController | null>(null)
  const logEndRef = useRef<HTMLDivElement | null>(null)

  const loadCatalogue = useCallback(async () => {
    setCatalogueError(null)
    try {
      const list = await binaries.available()
      setCatalogue(list)
      setPicked(defaultSelection(list, installedIds(useSettings.getState().binaries)))
    } catch (e) {
      setCatalogue(null)
      setCatalogueError(String(e))
    }
  }, [])

  useEffect(() => {
    if (!open || catalogue || catalogueError) return
    void loadCatalogue()
  }, [open, catalogue, catalogueError, loadCatalogue])

  useEffect(() => () => abortRef.current?.abort(), [])

  useEffect(() => {
    if (!open) return
    let unlisten: (() => void) | undefined
    let cancelled = false
    void subscribeBinaryEvents({
      download: (p) => setDownloads((d) => ({ ...d, [p.name]: p })),
    })
      .then((u) => {
        if (cancelled) u()
        else unlisten = u
      })
      .catch(() => { /* nothing to do */ })
    return () => {
      cancelled = true
      unlisten?.()
    }
  }, [open])

  useEffect(() => {
    logEndRef.current?.scrollIntoView({ block: "end" })
  }, [log])

  const selected = (catalogue ?? []).filter((b) => picked[b.name])
  const alreadyInstalled = (catalogue ?? []).filter((b) => installed.has(b.name)).length
  const close = () => {
    setOpen(false)
    if (!running) {
      setStep(1)
      setProgress({})
      setLog([])
      setDownloads({})
      setCancelling(false)
    }
  }

  const install = async () => {
    const controller = new AbortController()
    abortRef.current = controller
    setRunning(true)
    setCancelling(false)
    setStep(3)
    setLog([])
    setDownloads({})
    setProgress(Object.fromEntries(selected.map((b) => [b.name, { state: "queued" as const }])))

    for (const b of selected) {
      if (controller.signal.aborted) {
        setProgress((p) => ({ ...p, [b.name]: { state: "skipped" } }))
        continue
      }
      setProgress((p) => ({ ...p, [b.name]: { state: "installing", phase: "Starting…" } }))
      setLog((l) => appendLog(l, [`── ${b.name} ${b.version}`], LOG_LIMIT))
      try {
        const result = await runJob(() => jobs.installBinary(b.name), {
          signal: controller.signal,
          onProgress: (jp) => {
            setProgress((p) => ({
              ...p,
              [b.name]: { state: "installing", phase: jp.phase || "Working…" },
            }))
            if (jp.log.length > 0) setLog((l) => appendLog(l, jp.log, LOG_LIMIT))
          },
        })
        setProgress((p) => ({
          ...p,
          [b.name]:
            result.state === "succeeded"
              ? { state: "done" }
              : result.state === "cancelled"
                ? { state: "cancelled" }
                : { state: "failed", detail: result.error ?? "the install failed" },
        }))
      } catch (e) {
        setProgress((p) => ({ ...p, [b.name]: { state: "failed", detail: String(e) } }))
      }
    }

    abortRef.current = null
    setRunning(false)
    setCancelling(false)
    void refreshBinaries()
  }

  const cancel = () => {
    setCancelling(true)
    abortRef.current?.abort()
  }

  const rows = Object.values(progress)
  const done = rows.filter((r) => r.state === "done").length
  const failed = rows.filter((r) => r.state === "failed").length
  const stopped = rows.filter(
    (r) => r.state === "cancelled" || r.state === "skipped",
  ).length
  const finished = !running && step === 3

  return (
    <Dialog open={open} onOpenChange={(o) => !o && !running && close()}>
      <DialogContent className="sm:max-w-2xl" showCloseButton={false}>
        <DialogHeader>
          {step === 1 && <KaarrotMark size={40} className="mb-1" />}
          <DialogTitle>
            {step === 1
              ? "Welcome to Kaarrot"
              : step === 2
                ? "Choose components"
                : running
                  ? cancelling
                    ? "Stopping"
                    : "Installing"
                  : failed > 0
                    ? "Finished with errors"
                    : stopped > 0
                      ? "Stopped"
                      : "Installed"}
          </DialogTitle>
          <DialogDescription>
            {step === 1
              ? "Fresh PHP development — let's set up your local stack."
              : step === 2
                ? "Pick what to install now. You can come back for the rest."
                : running
                  ? cancelling
                    ? "Waiting for the daemon to unwind the download it started."
                    : "Downloading and verifying each component in turn."
                  : failed > 0
                    ?
                      `${failed} of ${rows.length} didn't install${stopped > 0 ? `, ${stopped} stopped` : ""}.${done > 0 ? ` ${done} ${done === 1 ? "is" : "are"} installed and ready.` : ""}`
                    : stopped > 0
                      ? `You stopped after ${done} of ${rows.length}. Nothing half-installed was left behind.`
                      : "Everything you picked is on disk and ready."}
          </DialogDescription>
        </DialogHeader>

        {step === 1 && (
          <div className="grid grid-cols-3 gap-2">
            {HIGHLIGHTS.map((h) => (
              <div key={h.title} className="rounded-lg border border-border bg-secondary p-3">
                <h.icon className="mb-2 size-5 text-primary" />
                <div className="text-[12.5px] font-semibold">{h.title}</div>
                <div className="text-[11px] text-muted-foreground">{h.desc}</div>
              </div>
            ))}
          </div>
        )}

        {step === 2 && (
          <div className="flex flex-col gap-2">
            {catalogueError ? (
              <div className="rounded-lg border border-destructive/40 bg-destructive/10 px-3.5 py-3">
                <p className="text-[12.5px] font-semibold text-foreground">
                  Kaarrot couldn't read its list of components.
                </p>
                <p className="mt-1 text-[11.5px] text-muted-foreground">
                  {catalogueError}
                </p>
                <Button
                  variant="secondary"
                  size="sm"
                  className="mt-2.5"
                  onClick={() => void loadCatalogue()}
                >
                  Try again
                </Button>
              </div>
            ) : !catalogue ? (
              <div className="grid grid-cols-2 gap-2" aria-busy>
                {[0, 1, 2, 3].map((i) => (
                  <Skeleton key={i} className="h-12 rounded-lg" />
                ))}
              </div>
            ) : (
              <>
                <div className="grid max-h-[46vh] grid-cols-2 gap-2 overflow-y-auto">
                  {catalogue.map((c) => {
                    const role = roleOf(c.name)
                    const isInstalled = installed.has(c.name)
                    return (
                      <label
                        key={c.name}
                        className="flex items-center gap-2.5 rounded-lg border border-border bg-secondary px-3 py-2"
                      >
                        <div className="min-w-0 flex-1">
                          <div className="flex items-center gap-1.5 font-mono text-[12.5px] font-semibold">
                            <span className="truncate">
                              {c.name} {c.version}
                            </span>
                            {isInstalled ? (
                              <span className="flex shrink-0 items-center gap-1 font-sans text-[10.5px] font-semibold text-success">
                                <Check className="size-3" /> installed
                              </span>
                            ) : null}
                          </div>
                          {role ? (
                            <div className="truncate text-[11px] text-muted-foreground">
                              {role}
                            </div>
                          ) : null}
                        </div>
                        <Switch
                          checked={picked[c.name] ?? false}
                          onCheckedChange={(v) =>
                            setPicked((s) => ({ ...s, [c.name]: v }))
                          }
                          aria-label={`${isInstalled ? "Reinstall" : "Install"} ${c.name}`}
                        />
                      </label>
                    )
                  })}
                </div>
                <div className="text-right text-[11.5px] text-muted-foreground">
                  {selected.length} of {catalogue.length} selected
                  {alreadyInstalled > 0 ? ` · ${alreadyInstalled} already installed` : ""}
                </div>
              </>
            )}
          </div>
        )}

        {step === 3 && (
          <div className="flex min-h-0 flex-col gap-2">
            <div className="flex max-h-[30vh] flex-col gap-2 overflow-y-auto">
              {selected.map((c) => {
                const row = progress[c.name] ?? { state: "queued" as const }
                const download = downloads[c.name]
                const bar =
                  row.state === "installing" && download && download.totalBytes > 0
                    ? download
                    : null
                return (
                  <div
                    key={c.name}
                    className="flex items-center gap-3 rounded-lg border border-border bg-secondary px-3 py-2"
                  >
                    <div className="min-w-0 flex-1">
                      <div className="font-mono text-[12.5px] font-semibold">
                        {c.name} {c.version}
                      </div>
                      {row.state === "failed" && row.detail ? (
                        <div className="mt-0.5 text-[11px] text-muted-foreground">
                          {row.detail}
                        </div>
                      ) : null}
                      {bar ? (
                        <Progress
                          value={bar.percent}
                          aria-label={`Downloading ${c.name}`}
                          className="mt-1.5"
                        />
                      ) : null}
                    </div>
                    <span
                      className={cn(
                        "flex shrink-0 items-center gap-1.5 text-[11px] whitespace-nowrap",
                        row.state === "done"
                          ? "text-success"
                          : row.state === "failed"
                            ? "text-destructive"
                            : "text-muted-foreground",
                      )}
                    >
                      {row.state === "done" ? (
                        <>
                          <Check className="size-3.5" /> installed
                        </>
                      ) : row.state === "failed" ? (
                        <>
                          <X className="size-3.5" /> failed
                        </>
                      ) : row.state === "cancelled" ? (
                        <>
                          <Ban className="size-3.5" /> stopped
                        </>
                      ) : row.state === "skipped" ? (
                        <>
                          <Minus className="size-3.5" /> skipped
                        </>
                      ) : row.state === "installing" ? (
                        <>
                          <Spinner className="size-3.5" />
                          {/* The daemon's own phase label — "Downloading",
                              "Verifying", "Extracting" — rather than one word
                              that covers a four-minute download. */}
                          {row.phase ?? "installing"}
                        </>
                      ) : (
                        "waiting"
                      )}
                    </span>
                  </div>
                )
              })}
            </div>

            {/* What the daemon is actually saying, live. The whole reason a
                long install is a job and not an awaited call. */}
            {log.length > 0 ? (
              <div className="h-[136px] overflow-y-auto rounded-lg border border-border bg-background px-2.5 py-2">
                {log.map((line, i) => (
                  <div
                    key={`${i}-${line}`}
                    className="font-mono text-[11px] leading-[1.6] break-all text-muted-foreground select-text"
                  >
                    {line}
                  </div>
                ))}
                <div ref={logEndRef} />
              </div>
            ) : running ? (
              <div className="flex h-[136px] items-center justify-center rounded-lg border border-border bg-background">
                <span className="text-[11.5px] text-muted-foreground">
                  Waiting for the first line of output…
                </span>
              </div>
            ) : null}

            {finished ? <TrustHttpsOffer /> : null}
          </div>
        )}

        <DialogFooter className="flex-row items-center gap-2">
          <div className="mr-auto font-mono text-[11px] text-muted-foreground">
            step {step} / 3
          </div>
          {step < 3 && (
            <>
              <Button
                variant="secondary"
                disabled={step === 1}
                onClick={() => setStep((s) => s - 1)}
              >
                Back
              </Button>
              <Button variant="ghost" onClick={close}>
                Skip setup
              </Button>
            </>
          )}
          {step === 1 && <Button onClick={() => setStep(2)}>Next</Button>}
          {step === 2 && (
            <Button disabled={selected.length === 0} onClick={() => void install()}>
              Install {selected.length || ""}
            </Button>
          )}
          {running && (
            <Button variant="secondary" disabled={cancelling} onClick={cancel}>
              {cancelling ? <Spinner /> : <X />}
              {cancelling ? "Stopping…" : "Cancel"}
            </Button>
          )}
          {finished && <Button onClick={close}>Done</Button>}
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}
