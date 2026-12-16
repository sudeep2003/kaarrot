import { Play, Square } from "lucide-react"
import { Button } from "@/components/ui/button"
import { Skeleton } from "@/components/ui/skeleton"
import { Panel, StatCard, ScreenHeader } from "@/components/shell/Panel"
import { useUI } from "@/store/ui"
import { useServices } from "@/store/services"
import { useProjects } from "@/store/projects"
import { stackIsRunning, startAllServices, stopAllServices } from "@/lib/serviceActions"
import { usePhp } from "@/store/php"
import { useNode } from "@/store/node"
import { useMail } from "@/store/mail"
import { useLogs } from "@/store/logs"
import { useSystem } from "@/store/system"
import { useSsl } from "@/store/ssl"
import { attentionCount, useDoctor } from "@/store/doctor"
import { cn, fmtLogTime } from "@/lib/utils"
import type { Alert } from "@/lib/types"

const SYSTEM_GAUGES = ["CPU", "Memory", "Disk"] as const

export function OverviewScreen() {
  const { setView, openModal } = useUI()
  const services = useServices((s) => s.services)
  const projects = useProjects((s) => s.projects)
  const activePhp = usePhp((s) => s.active)
  const activeNode = useNode((s) => s.active)
  const mailCount = useMail((s) => s.messages.length)
  const logs = useLogs((s) => s.lines)
  const certs = useSsl((s) => s.certs)
  const { metrics, uptime } = useSystem()
  const servicesError = useServices((s) => s.error)
  const projectsError = useProjects((s) => s.error)
  const sslError = useSsl((s) => s.error)
  const mailError = useMail((s) => s.error)
  const doctorAttention = useDoctor((s) => (s.checkedAt ? attentionCount(s.findings) : 0))
  const doctorWorstIsFailure = useDoctor((s) => s.findings.some((f) => f.severity === "fail"))

  const running = services.filter((s) => s.status === "running").length
  const anyRunning = stackIsRunning(services)
  const sslCount = projects.filter((p) => p.ssl).length

  const ports = [
    ...new Set(services.filter((s) => s.status === "running").map((s) => s.port)),
  ].sort((a, b) => a - b)

  const readFailures = (
    [
      ["services", "the services", servicesError],
      ["projects", "your projects", projectsError],
      ["ssl", "the SSL certificates", sslError],
      ["mail", "the captured mail", mailError],
    ] as const
  )
    .filter(([, , err]) => err !== null)
    .map(
      ([view, what, err]): Alert => ({
        id: `unread-${view}`,
        text: `Kaarrot couldn't read ${what}: ${err}`,
        btn: "Open",
        severity: "error",
        action: view,
      }),
    )

  const alerts: Alert[] = [
    ...readFailures,
    ...services
      .filter((s) => s.conflict)
      .map((s): Alert => ({
        id: `conflict-${s.id}`,
        text: `${s.name} can't bind port ${s.port} — another process holds it`,
        btn: "Fix",
        severity: "error",
        action: "services",
      })),
    ...certs
      .filter((c) => c.state === "expired")
      .map((c): Alert => ({
        id: `cert-expired-${c.host}`,
        text: `${c.host} SSL certificate has expired`,
        btn: "Renew",
        severity: "error",
        action: "ssl",
      })),
    ...certs
      .filter((c) => c.state === "expiring")
      .map((c): Alert => ({
        id: `cert-expiring-${c.host}`,
        text: `${c.host} SSL certificate expires soon (${c.expiry})`,
        btn: "Renew",
        severity: "warn",
        action: "ssl",
      })),
    ...(doctorAttention > 0
      ? [
          {
            id: "doctor-findings",
            text:
              doctorAttention === 1
                ? "Doctor found 1 thing worth a look"
                : `Doctor found ${doctorAttention} things worth a look`,
            btn: "Open",
            severity: doctorWorstIsFailure ? "error" : "warn",
            action: "doctor",
          } satisfies Alert,
        ]
      : []),
  ]

  const sysBars = metrics
    ? [
        { label: "CPU", value: `${metrics.cpu}%`, w: metrics.cpu, color: "bg-primary" },
        {
          label: "Memory",
          value: `${metrics.ramUsed}/${metrics.ramTotal} GB`,
          w: metrics.ramTotal > 0 ? (metrics.ramUsed / metrics.ramTotal) * 100 : 0,
          color: "bg-success",
        },
        { label: "Disk", value: `${metrics.disk}%`, w: metrics.disk, color: "bg-info" },
      ]
    : null

  return (
    <div className="min-h-0 flex-1 overflow-y-auto px-[18px] py-3.5">
      <div className="mb-3">
        <ScreenHeader title="Overview">
          {/* Through `serviceActions`, like every other surface that offers
              this: the bare store call it replaces started (or stopped) every
              service and then said nothing at all, whatever happened. */}
          {services.length > 0 && (
            <Button
              variant={anyRunning ? "secondary" : "default"}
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
          <Button
            variant="secondary"
            onClick={() => openModal({ kind: "newProject" })}
          >
            + New project
          </Button>
        </ScreenHeader>
      </div>

      {/* Stat cards */}
      <div className="mb-3 grid grid-cols-[repeat(auto-fit,minmax(160px,1fr))] gap-3">
        <StatCard onClick={() => setView("services")}>
          {/* "—" rather than a 0 nobody read. */}
          <div className="flex items-baseline gap-1.5">
            <span className="text-[22px] font-extrabold tracking-tight">
              {servicesError ? "—" : running}
            </span>
            {servicesError ? null : (
              <>
                <span className="text-[12px] font-semibold text-muted-foreground">
                  / {services.length}
                </span>
                <span className="ml-auto size-[7px] rounded-full bg-success shadow-[0_0_7px_var(--success)]" />
              </>
            )}
          </div>
          <div className="mt-0.5 text-[11px] font-semibold text-muted-foreground">
            services running
          </div>
        </StatCard>

        <StatCard onClick={() => setView("projects")}>
          <div className="text-[22px] font-extrabold tracking-tight">
            {projectsError ? "—" : projects.length}
          </div>
          <div className="mt-0.5 text-[11px] font-semibold text-muted-foreground">
            {projectsError ? "projects" : `projects · ${sslCount} SSL`}
          </div>
        </StatCard>

        <StatCard onClick={() => setView("php")}>
          <div className="flex items-baseline gap-1.5">
            <span className="text-[11px] font-semibold text-muted-foreground">
              PHP
            </span>
            <span className="font-mono text-[19px] font-extrabold tracking-tight text-primary">
              {activePhp || "—"}
            </span>
          </div>
          {/* Says which runtime it is about: unlabelled, "no version selected"
              read as a contradiction of the PHP figure right above it. */}
          <div className="mt-0.5 text-[11px] font-semibold text-muted-foreground">
            {activeNode ? `Node.js ${activeNode} · global` : "no Node.js installed"}
          </div>
        </StatCard>

        <StatCard onClick={() => setView("mail")}>
          <div className="text-[22px] font-extrabold tracking-tight">
            {mailError && mailCount === 0 ? "—" : mailCount}
          </div>
          <div className="mt-0.5 text-[11px] font-semibold text-muted-foreground">
            emails caught locally
          </div>
        </StatCard>
      </div>

      <div className="flex flex-wrap items-stretch gap-3">
        {/* Left column */}
        <div className="flex min-w-0 flex-[1.55_1_340px] flex-col gap-3">
          <Panel>
            <div className="mb-2.5 flex items-center">
              <div className="text-[13px] font-bold">Services</div>
              <div className="flex-1" />
              <button
                onClick={() => setView("services")}
                className="text-[11px] font-semibold text-muted-foreground hover:text-primary"
              >
                manage →
              </button>
            </div>
            <div className="grid grid-cols-[repeat(auto-fill,minmax(148px,1fr))] gap-1.5">
              {services.map((s) => (
                <button
                  key={s.id}
                  onClick={() => setView("services")}
                  className="flex items-center gap-2 rounded-lg border border-border bg-secondary px-2.5 py-2.5 text-left transition-colors hover:border-primary"
                >
                  <span
                    className={cn(
                      "size-2 shrink-0 rounded-full",
                      s.status === "running" ? "bg-success" : "bg-border",
                    )}
                  />
                  <div className="min-w-0 flex-1">
                    <div className="truncate text-[11.5px] font-semibold">
                      {s.name}
                    </div>
                    <div className="truncate font-mono text-[10px] text-muted-foreground">
                      :{s.port} · {s.status}
                    </div>
                  </div>
                </button>
              ))}
            </div>
          </Panel>

          <Panel className="flex min-h-[170px] flex-1 flex-col">
            <div className="mb-2 flex items-center">
              <div className="text-[13px] font-bold">Recent activity</div>
              <div className="flex-1" />
              <button
                onClick={() => setView("logs")}
                className="text-[11px] font-semibold text-muted-foreground hover:text-primary"
              >
                logs →
              </button>
            </div>
            <div className="flex-1 overflow-hidden rounded-lg bg-background p-2.5 font-mono text-[11px] leading-[1.8] select-text">
              {logs.length === 0 ? (
                <p className="text-muted-foreground">
                  Nothing logged yet. Start a service and its output appears here.
                </p>
              ) : null}
              {/* The newest six, oldest of them first — the store appends, so
                  the head of the list is the *oldest* output, which is what this
                  panel showed under "Recent activity". Times as the Logs screen
                  shows them, not the raw RFC-3339 stamp. */}
              {logs.slice(-6).map((l, i) => (
                <div key={i} className="flex gap-2">
                  <span className="whitespace-nowrap text-muted-foreground/60">
                    {fmtLogTime(l.time)}
                  </span>
                  <span className="whitespace-nowrap text-muted-foreground">
                    {l.svc}
                  </span>
                  <span className="min-w-0 flex-1 truncate text-foreground/80">
                    {l.msg}
                  </span>
                </div>
              ))}
            </div>
          </Panel>
        </div>

        {/* Right column */}
        <div className="flex min-w-0 flex-[1_1_260px] flex-col gap-3">
          <Panel>
            <div className="mb-1 flex items-center">
              <div className="text-[13px] font-bold">Needs attention</div>
              <div className="flex-1" />
              <span className="font-mono text-[10px] text-muted-foreground">
                {alerts.length}
              </span>
            </div>
            {alerts.length === 0 ? (
              <div className="px-0.5 py-1.5 text-[11.5px] text-muted-foreground">
                All clear — nothing needs attention.
              </div>
            ) : (
              alerts.map((a) => (
                <button
                  key={a.id}
                  onClick={() => setView(a.action)}
                  className="flex w-full items-center gap-2.5 border-b border-border px-0.5 py-2 text-left last:border-0 hover:bg-secondary"
                >
                  <span
                    className={cn(
                      "size-1.5 shrink-0 rounded-full",
                      a.severity === "warn"
                        ? "bg-warning"
                        : a.severity === "error"
                          ? "bg-destructive"
                          : "bg-info",
                    )}
                  />
                  <span className="min-w-0 flex-1 truncate text-[11.5px] text-foreground">
                    {a.text}
                  </span>
                  <span className="whitespace-nowrap text-[10.5px] font-semibold text-primary">
                    {a.btn} →
                  </span>
                </button>
              ))
            )}
          </Panel>

          <Panel>
            <div className="mb-3 text-[13px] font-bold">System</div>
            {sysBars
              ? sysBars.map((m) => (
                  <div key={m.label} className="mb-2.5">
                    <div className="mb-1 flex justify-between text-[11px] text-muted-foreground">
                      <span>{m.label}</span>
                      <span className="font-mono">{m.value}</span>
                    </div>
                    <div className="h-1 overflow-hidden rounded-sm bg-border">
                      <div
                        className={cn(
                          "h-full rounded-sm transition-[width] duration-700",
                          m.color,
                        )}
                        style={{ width: `${m.w}%` }}
                      />
                    </div>
                  </div>
                ))
              : SYSTEM_GAUGES.map((label) => (
                  <div key={label} className="mb-2.5" aria-busy>
                    <div className="mb-1 flex justify-between text-[11px] text-muted-foreground">
                      <span>{label}</span>
                      <Skeleton className="h-3 w-14 rounded-sm" />
                    </div>
                    <div className="h-1 overflow-hidden rounded-sm bg-border" />
                  </div>
                ))}
            <div className="flex flex-wrap items-center gap-1.5 border-t border-border pt-2.5">
              <span className="text-[10.5px] text-muted-foreground">ports</span>
              {ports.map((p) => (
                <span
                  key={p}
                  className="rounded border border-border bg-secondary px-1.5 py-px font-mono text-[10px]"
                >
                  {p}
                </span>
              ))}
              <div className="flex-1" />
              {uptime ? (
                <span className="text-[10.5px] text-muted-foreground">up {uptime}</span>
              ) : null}
            </div>
          </Panel>

          <Panel>
            <div className="mb-2 flex items-center">
              <div className="text-[13px] font-bold">Projects</div>
              <div className="flex-1" />
              <button
                onClick={() => setView("projects")}
                className="text-[11px] font-semibold text-muted-foreground hover:text-primary"
              >
                all →
              </button>
            </div>
            <div className="flex flex-col gap-1.5">
              {projects.slice(0, 4).map((p) => (
                <div
                  key={p.id}
                  className="flex items-center gap-2.5 rounded-lg border border-border bg-secondary px-2.5 py-2"
                >
                  <div className="grid size-[22px] shrink-0 place-items-center rounded-md bg-primary/15 font-mono text-[10px] font-extrabold text-primary">
                    {p.name[0].toUpperCase()}
                  </div>
                  <div className="min-w-0 flex-1">
                    <div className="truncate text-[11.5px] font-semibold">
                      {p.name}
                    </div>
                    <div className="truncate font-mono text-[10px] text-muted-foreground">
                      {p.url} · PHP {p.phpVer}
                    </div>
                  </div>
                  <button
                    onClick={() => setView("projects")}
                    className="rounded-md border border-border px-2.5 py-1 text-[10.5px] font-semibold text-muted-foreground hover:border-muted-foreground hover:text-foreground"
                  >
                    Open
                  </button>
                </div>
              ))}
            </div>
          </Panel>
        </div>
      </div>
    </div>
  )
}
