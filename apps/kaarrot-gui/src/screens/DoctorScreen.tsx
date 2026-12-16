import { useEffect, useRef, useState } from "react"
import {
  Check,
  CircleAlert,
  Copy,
  Info,
  RotateCw,
  Stethoscope,
  TriangleAlert,
  X,
  type LucideIcon,
} from "lucide-react"
import { toast } from "sonner"

import { Button } from "@/components/ui/button"
import { Skeleton } from "@/components/ui/skeleton"
import { Spinner } from "@/components/ui/spinner"
import { Panel, ScreenHeader } from "@/components/shell/Panel"
import { useDoctor } from "@/store/doctor"
import { usePhp } from "@/store/php"
import { useServices } from "@/store/services"
import { useSettings } from "@/store/settings"
import { useUI } from "@/store/ui"
import { services as servicesApi, jobs as jobsApi } from "@/lib/ipc"
import { runJob } from "@/lib/jobs"
import {
  groupBySeverity,
  remedyAction,
  remedyCommand,
  serviceLabel,
  type RemedyAction,
} from "@/lib/doctor"
import { cn } from "@/lib/utils"
import type { Diagnosis, Severity } from "@/lib/types"

const SEVERITY: Record<
  Severity,
  { icon: LucideIcon; surface: string; tint: string; heading: string }
> = {
  fail: {
    icon: CircleAlert,
    surface: "border-destructive/35 bg-destructive/[0.07]",
    tint: "text-destructive",
    heading: "Needs fixing",
  },
  warn: {
    icon: TriangleAlert,
    surface: "border-warning/35 bg-warning/[0.06]",
    tint: "text-warning",
    heading: "Worth a look",
  },
  ok: {
    icon: Info,
    surface: "border-border bg-secondary/50",
    tint: "text-muted-foreground",
    heading: "Also worth knowing",
  },
}

function clockTime(at: Date): string {
  return at.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" })
}

function RemedyLine({ remedy }: { remedy: string }) {
  const [copied, setCopied] = useState(false)
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null)
  const command = remedyCommand(remedy)

  useEffect(() => () => {
    if (timer.current) clearTimeout(timer.current)
  }, [])

  const copy = async () => {
    try {
      await navigator.clipboard.writeText(command?.text ?? remedy)
      setCopied(true)
      if (timer.current) clearTimeout(timer.current)
      timer.current = setTimeout(() => setCopied(false), 1400)
    } catch (e) {
      toast.error(`Kaarrot couldn't copy that: ${String(e)}`)
    }
  }

  const copyButton = (
    <Button
      variant="ghost"
      size="sm"
      className="shrink-0"
      onClick={() => void copy()}
      aria-label={copied ? "Copied" : command ? "Copy this command" : "Copy this guidance"}
    >
      {copied ? <Check className="text-success" /> : <Copy />}
      {copied ? "Copied" : "Copy"}
    </Button>
  )

  if (!command) {
    return (
      <div className="mt-2 flex items-start gap-2">
        <p className="min-w-0 flex-1 py-1 text-[12px] leading-relaxed text-foreground/85 select-text">
          {remedy}
        </p>
        {copyButton}
      </div>
    )
  }

  return (
    <div className="mt-2.5 flex items-start gap-2 rounded-lg border border-border bg-background/70 py-1.5 pr-1.5 pl-2.5">
      <code className="min-w-0 flex-1 py-1 font-mono text-[11.5px] leading-relaxed break-words text-foreground select-text">
        {command.text}
      </code>
      {command.template ? (
        <span className="shrink-0 py-1 text-[10.5px] whitespace-nowrap text-muted-foreground">
          fill in the {"<…>"} parts
        </span>
      ) : null}
      {copyButton}
    </div>
  )
}

interface FindingProps {
  finding: Diagnosis
  action: RemedyAction | null
  phase: string | null
  cancellable: boolean
  blocked: boolean
  onAct: () => void
  onCancel: () => void
}

function Finding({
  finding,
  action,
  phase,
  cancellable,
  blocked,
  onAct,
  onCancel,
}: FindingProps) {
  const look = SEVERITY[finding.severity]
  const Icon = look.icon
  const running = phase !== null

  return (
    <div className={cn("rounded-xl border p-3.5", look.surface)}>
      <div className="flex items-start gap-2.5">
        <Icon className={cn("mt-px size-4 shrink-0", look.tint)} aria-hidden />
        <h3 className="min-w-0 flex-1 text-[13px] leading-snug font-bold">{finding.title}</h3>
        <code className="shrink-0 font-mono text-[10px] text-muted-foreground">
          {finding.code}
        </code>
      </div>

      <p className="mt-1.5 max-w-[74ch] pl-[26px] text-[11.5px] leading-relaxed text-muted-foreground select-text">
        {finding.detail}
      </p>

      <div className="pl-[26px]">
        {finding.remedy ? <RemedyLine remedy={finding.remedy} /> : null}

        {action ? (
          <div className="mt-2.5 flex items-center gap-2.5">
            {running ? (
              <>
                <Spinner className="size-3.5 text-muted-foreground" />
                <span className="min-w-0 flex-1 truncate text-[11.5px] text-muted-foreground">
                  {phase}
                </span>
                {cancellable ? (
                  <Button variant="secondary" size="sm" onClick={onCancel}>
                    <X />
                    Cancel
                  </Button>
                ) : null}
              </>
            ) : (
              <Button
                variant={finding.severity === "fail" ? "default" : "secondary"}
                size="sm"
                disabled={blocked}
                onClick={onAct}
              >
                {action.label}
              </Button>
            )}
          </div>
        ) : null}
      </div>
    </div>
  )
}

function Group({
  severity,
  findings,
  children,
}: {
  severity: Severity
  findings: Diagnosis[]
  children: (finding: Diagnosis, index: number) => React.ReactNode
}) {
  if (findings.length === 0) return null
  return (
    <section className="flex flex-col gap-2">
      <h2 className="mt-1 flex items-baseline gap-2 text-[11px] font-semibold tracking-wide text-muted-foreground uppercase">
        {SEVERITY[severity].heading}
        <span className="font-mono text-[10.5px] normal-case">{findings.length}</span>
      </h2>
      {findings.map(children)}
    </section>
  )
}

function AllClear({ finding, checkedAt }: { finding: Diagnosis | null; checkedAt: Date | null }) {
  return (
    <Panel className="flex items-start gap-4 p-6">
      <span className="flex size-11 shrink-0 items-center justify-center rounded-full bg-success/12">
        <Check className="size-6 text-success" aria-hidden />
      </span>
      <div className="min-w-0">
        <h2 className="text-[17px] font-bold tracking-tight">
          {finding?.title ?? "All checks passed"}
        </h2>
        <p className="mt-1.5 max-w-[64ch] text-[12.5px] leading-relaxed text-muted-foreground">
          {finding?.detail ?? "Daemon, ports, certificates, PHP and services look healthy."}
        </p>
        {checkedAt ? (
          <p className="mt-3 font-mono text-[11px] text-muted-foreground">
            checked {clockTime(checkedAt)}
          </p>
        ) : null}
      </div>
    </Panel>
  )
}

export function DoctorScreen() {
  const findings = useDoctor((s) => s.findings)
  const checkedAt = useDoctor((s) => s.checkedAt)
  const runId = useDoctor((s) => s.runId)
  const loading = useDoctor((s) => s.loading)
  const error = useDoctor((s) => s.error)
  const run = useDoctor((s) => s.run)

  const setView = useUI((s) => s.setView)
  const openModal = useUI((s) => s.openModal)
  const setFirstRunOpen = useUI((s) => s.setFirstRunOpen)
  const refreshPhp = usePhp((s) => s.refresh)

  const busy = useDoctor((s) => s.remedy)
  const setBusy = useDoctor((s) => s.setRemedy)
  const startCancellableRemedy = useDoctor((s) => s.startCancellableRemedy)
  const cancelRemedy = useDoctor((s) => s.cancelRemedy)
  const endRemedy = useDoctor((s) => s.endRemedy)

  const act = async (key: string, action: RemedyAction) => {
    switch (action.kind) {
      case "navigate":
        setView(action.view)
        return
      case "openInstaller":
        setFirstRunOpen(true)
        return
      case "newProject":
        openModal({ kind: "newProject" })
        return
      case "restartService": {
        setBusy({
          key,
          phase: `Restarting ${serviceLabel(action.service)}…`,
          cancellable: false,
        })
        try {
          const known = useServices
            .getState()
            .services.some((s) => s.id === action.service)
          if (known) await useServices.getState().restart(action.service)
          else await servicesApi.restart(action.service)
          toast.success(`Restarted ${serviceLabel(action.service)}`)
          await run()
        } catch (e) {
          toast.error(`Couldn't restart ${serviceLabel(action.service)}: ${String(e)}`)
        } finally {
          setBusy(null)
        }
        return
      }
      case "installBinary":
      case "reinstallBinary": {
        const signal = startCancellableRemedy(key, "Starting…")
        try {
          const result = await runJob(
            () =>
              action.kind === "installBinary"
                ? jobsApi.installBinary(action.name)
                : jobsApi.reinstallBinary(action.name),
            {
              signal,
              onProgress: (p) =>
                setBusy({ key, phase: p.phase || "Working…", cancellable: true }),
            },
          )
          if (result.state === "succeeded") {
            toast.success(`Installed ${action.name}`)
            void useSettings.getState().refreshBinaries()
            void refreshPhp()
            await run()
          } else if (result.state === "cancelled") {
            toast.info(`Cancelled installing ${action.name}`)
          } else {
            toast.error(
              `Couldn't install ${action.name}: ${result.error ?? "the install failed"}`,
            )
          }
        } catch (e) {
          toast.error(`Couldn't install ${action.name}: ${String(e)}`)
        } finally {
          endRemedy()
        }
      }
    }
  }

  const groups = groupBySeverity(findings)
  const notes = groups.ok.filter((f) => f.code !== "all_good")
  const allGood = groups.ok.find((f) => f.code === "all_good") ?? null
  const clear = groups.fail.length === 0 && groups.warn.length === 0
  const firstRun = findings.length === 0 && checkedAt === null

  const renderFinding = (finding: Diagnosis, index: number) => {
    const key = `${finding.code}:${index}`
    const action = remedyAction(finding)
    return (
      <Finding
        key={key}
        finding={finding}
        action={action}
        phase={busy?.key === key ? busy.phase : null}
        cancellable={busy?.key === key ? busy.cancellable : false}
        blocked={busy !== null}
        onAct={() => {
          if (action) void act(key, action)
        }}
        onCancel={cancelRemedy}
      />
    )
  }

  return (
    <div className="min-h-0 flex-1 overflow-y-auto px-[18px] py-3.5">
      <div className="mb-3">
        <ScreenHeader
          title="Doctor"
          subtitle={
            checkedAt ? (
              <span className="font-mono">checked {clockTime(checkedAt)}</span>
            ) : undefined
          }
        >
          <Button variant="default" disabled={loading} onClick={() => void run()}>
            {loading ? <Spinner /> : <RotateCw />}
            {loading ? "Checking…" : "Run checks"}
          </Button>
        </ScreenHeader>
      </div>

      {/* A failed re-run must not blank a result that was true when it was
          taken, so it reports itself above the findings it couldn't replace. */}
      {error && !firstRun ? (
        <div className="mb-3 rounded-lg border border-destructive/40 bg-destructive/10 px-3.5 py-2.5">
          <p className="text-[12.5px] font-semibold text-foreground">
            Couldn't re-run the checks — showing the result from{" "}
            {checkedAt ? clockTime(checkedAt) : "the last run"}.
          </p>
          <p className="mt-1 text-[11.5px] text-muted-foreground select-text">{error}</p>
        </div>
      ) : null}

      {firstRun && error ? (
        <Panel className="px-3.5 py-3">
          <p className="text-[12.5px] font-semibold text-foreground">
            Kaarrot couldn't run its health checks.
          </p>
          <p className="mt-1 text-[11.5px] text-muted-foreground select-text">{error}</p>
          <Button variant="secondary" size="sm" className="mt-2.5" onClick={() => void run()}>
            Try again
          </Button>
        </Panel>
      ) : firstRun && loading ? (
        <div className="flex flex-col gap-2" aria-busy>
          <Skeleton className="h-[92px] rounded-xl" />
          <Skeleton className="h-[92px] rounded-xl" />
          <Skeleton className="h-[92px] rounded-xl" />
        </div>
      ) : firstRun ? (
        <Panel className="flex items-start gap-4 p-6">
          <span className="flex size-11 shrink-0 items-center justify-center rounded-full bg-secondary">
            <Stethoscope className="size-6 text-muted-foreground" aria-hidden />
          </span>
          <div className="min-w-0">
            <h2 className="text-[17px] font-bold tracking-tight">Nothing checked yet</h2>
            <p className="mt-1.5 max-w-[64ch] text-[12.5px] leading-relaxed text-muted-foreground">
              Kaarrot inspects the daemon, the web ports, your local certificate
              authority, PHP and every managed service, then tells you what to do
              about anything it finds.
            </p>
            <Button variant="default" size="sm" className="mt-3" onClick={() => void run()}>
              <RotateCw />
              Run checks
            </Button>
          </div>
        </Panel>
      ) : (
        <div
          key={runId}
          className="flex animate-[resultIn_260ms_cubic-bezier(0.16,1,0.3,1)] flex-col gap-3"
        >
          {clear ? <AllClear finding={allGood} checkedAt={checkedAt} /> : null}
          <Group severity="fail" findings={groups.fail}>
            {renderFinding}
          </Group>
          <Group severity="warn" findings={groups.warn}>
            {renderFinding}
          </Group>
          <Group severity="ok" findings={notes}>
            {renderFinding}
          </Group>
        </div>
      )}
    </div>
  )
}
