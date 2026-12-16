import { AlertTriangle, Play, Square, Settings, RotateCw } from "lucide-react"
import { Button } from "@/components/ui/button"
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select"
import { ScreenHeader } from "@/components/shell/Panel"
import { LogStream } from "@/components/shell/LogView"
import { useUI } from "@/store/ui"
import { useServices } from "@/store/services"
import {
  restartService,
  stackIsRunning,
  startAllServices,
  stopAllServices,
  toggleService,
} from "@/lib/serviceActions"
import { cn, fmtMem, fmtUptime } from "@/lib/utils"
import type { ServiceStatus } from "@/lib/types"

export function ServicesScreen() {
  const { openModal } = useUI()
  const setFirstRunOpen = useUI((s) => s.setFirstRunOpen)
  const services = useServices((s) => s.services)
  const loading = useServices((s) => s.loading)
  const error = useServices((s) => s.error)
  const hydrate = useServices((s) => s.hydrate)
  const logTarget = useServices((s) => s.logTarget)
  const logs = useServices((s) => s.logs)
  const selectLogs = useServices((s) => s.selectLogs)
  const clearLogs = useServices((s) => s.clearLogs)

  const running = services.filter((s) => s.status === "running").length
  const anyRunning = stackIsRunning(services)

  const shownLogs = logs.filter((ln) => ln.svc === logTarget)

  const dotClass = (status: ServiceStatus["status"]) =>
    status === "running"
      ? "bg-success"
      : status === "starting"
        ? "bg-warning"
        : "bg-border"

  return (
    <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
      <div className="flex-none px-[18px] pt-3.5 pb-2.5">
        <ScreenHeader
          title="Services"
          subtitle={`${running} of ${services.length} running`}
        >
          {/* No "Custom…" action: adding a user-defined process needs an RPC
              the daemon doesn't have, and the dialog behind it only ever
              claimed to write a file. It returns when the engine can run one. */}
          {services.length > 0 && (
            <Button
              variant={anyRunning ? "secondary" : "default"}
              size="sm"
              onClick={() => void (anyRunning ? stopAllServices() : startAllServices())}
            >
              {anyRunning ? (
                <>
                  <Square /> Stop all
                </>
              ) : (
                <>
                  <Play /> Start all
                </>
              )}
            </Button>
          )}
        </ScreenHeader>
      </div>

      <div className="flex min-h-0 flex-1 flex-wrap gap-3 overflow-y-auto px-[18px] pb-4">
        {/* Left column — service list */}
        <div className="flex min-w-0 flex-[1.4_1_460px] flex-col gap-2">
          {error ? (
            <div className="rounded-xl border border-destructive/40 bg-destructive/10 px-3.5 py-3">
              <p className="text-[12.5px] font-semibold text-foreground">
                Kaarrot lost contact with its services.
              </p>
              <p className="mt-1 text-[11.5px] text-muted-foreground">{error}</p>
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
          {services.map((svc) => {
            const isRunning = svc.status === "running"
            const isDerived = svc.id === "php"
            return (
              <div
                key={svc.id}
                onClick={() => selectLogs(svc.id)}
                title="Show this service's log"
                className={cn(
                  "flex cursor-pointer flex-wrap items-center gap-2.5 rounded-xl border bg-card p-3 transition-colors",
                  svc.id === logTarget
                    ? "border-primary"
                    : "border-border hover:border-primary/50",
                )}
              >
                <span
                  className={cn(
                    "size-2.5 shrink-0 rounded-full",
                    dotClass(svc.status),
                  )}
                />
                <div className="w-[104px] shrink-0">
                  <div className="text-[13px] font-bold">{svc.name}</div>
                  <div className="truncate font-mono text-[10.5px] text-muted-foreground">
                    :{svc.port} · {svc.status}
                  </div>
                </div>

                {svc.conflict ? (
                  <span className="flex items-center gap-1 rounded border border-warning/40 bg-warning/10 px-1.5 py-0.5 font-mono text-[10px] font-semibold whitespace-nowrap text-warning">
                    <AlertTriangle className="size-3" aria-hidden /> port conflict
                  </span>
                ) : null}

                {/* Only readings the daemon actually takes. It reports no
                    per-service CPU, so no `cpu` column: a constant 0 in a row
                    of live numbers reads as an idle process, not a missing
                    one. The same goes for the "auto" switch that used to sit
                    here — the supervisor's crash-retry is fixed, not a
                    per-service setting, and the toggle persisted nothing. */}
                <div className="flex min-w-[150px] flex-1 gap-3 font-mono text-[11px] whitespace-nowrap text-muted-foreground">
                  <span>
                    mem <b className="text-foreground">{fmtMem(svc.mem)}</b>
                  </span>
                  <span>
                    up <b className="text-foreground">{fmtUptime(svc.uptime)}</b>
                  </span>
                </div>

                <Button
                  title="Config"
                  variant="outline"
                  size="icon-sm"
                  onClick={(e) => {
                    e.stopPropagation()
                    openModal({ kind: "configEditor", service: svc.id })
                  }}
                >
                  <Settings />
                </Button>
                <Button
                  title="Restart"
                  variant="outline"
                  size="icon-sm"
                  onClick={(e) => {
                    e.stopPropagation()
                    void restartService(svc.id)
                  }}
                >
                  <RotateCw />
                </Button>
                {isDerived ? (
                  <span
                    className="w-16 text-center font-mono text-[10px] tracking-[0.08em] text-muted-foreground"
                    title="PHP starts and stops with Apache and Nginx"
                  >
                    AUTO
                  </span>
                ) : (
                  <Button
                    variant={isRunning ? "destructive" : "default"}
                    size="sm"
                    className="w-16"
                    onClick={(e) => {
                      e.stopPropagation()
                      void toggleService(svc.id)
                    }}
                  >
                    {isRunning ? "Stop" : "Start"}
                  </Button>
                )}
              </div>
            )
          })}

          {/* Every service Kaarrot manages is in the list above, installed or
              not. There is deliberately no "available to install" section: a
              second list could only advertise services it can't provide. */}
          {services.length === 0 ? (
            <div className="rounded-xl border border-dashed border-border bg-card px-3.5 py-3">
              <p className="text-[12.5px] font-semibold text-foreground/70">
                {loading ? "Reading service status…" : "No services yet"}
              </p>
              {!loading && (
                <>
                  <p className="mt-1.5 text-[11.5px] leading-relaxed text-muted-foreground">
                    Install a web server, PHP and a database to start serving
                    sites.
                  </p>
                  <Button
                    variant="secondary"
                    size="sm"
                    className="mt-2.5"
                    onClick={() => setFirstRunOpen(true)}
                  >
                    Install components
                  </Button>
                </>
              )}
            </div>
          ) : null}
        </div>

        {/* Right column — live log panel. Fixed height + self-start so it stays a
            constant size and scrolls internally instead of growing with the log. */}
        <div className="flex h-[320px] min-w-0 flex-[1_1_340px] flex-col self-start overflow-hidden rounded-xl border border-border bg-background">
          <div className="flex flex-none items-center gap-2 border-b border-border px-3 py-1.5">
            <span className="size-[7px] shrink-0 animate-pulse rounded-full bg-success" />
            {/* Explicit picker — the log shown is chosen here, not by clicking a
                service row. Self-describing, so the interaction is discoverable. */}
            <Select value={logTarget} onValueChange={(v) => selectLogs(String(v))}>
              <SelectTrigger
                size="sm"
                className="h-7 gap-1.5 font-mono text-[11px] font-semibold"
                aria-label="Choose which service's log to view"
              >
                <SelectValue>
                  {(value) => services.find((s) => s.id === value)?.name ?? "—"}
                </SelectValue>
              </SelectTrigger>
              <SelectContent>
                {services.map((s) => (
                  <SelectItem key={s.id} value={s.id}>
                    {s.name}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
            <span className="font-mono text-[10px] text-muted-foreground">
              live
            </span>
            <div className="flex-1" />
            <button
              onClick={clearLogs}
              className="text-[10.5px] font-semibold text-muted-foreground hover:text-foreground"
            >
              clear
            </button>
          </div>
          {/* Same renderer as the Logs screen — one severity vocabulary, so a
              level can't read as a warning here and a notice there. The source
              column is dropped: this panel is already scoped to one service. */}
          <LogStream
            lines={shownLogs}
            showSource={false}
            emptyTitle={`No output from ${logTarget} yet.`}
            className="min-h-0 flex-1"
          />
        </div>
      </div>
    </div>
  )
}
