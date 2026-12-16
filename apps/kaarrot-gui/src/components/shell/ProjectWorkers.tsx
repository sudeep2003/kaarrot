import { useEffect, useState } from "react"
import { toast } from "sonner"
import { Play, RotateCw, ScrollText, Square } from "lucide-react"
import { Button } from "@/components/ui/button"
import { Input } from "@/components/ui/input"
import { Switch } from "@/components/ui/switch"
import { LogStream } from "@/components/shell/LogView"
import { useProjects, workerKey, type WorkerAction } from "@/store/projects"
import { workers as workersApi } from "@/lib/ipc"
import { cn, fmtUptime } from "@/lib/utils"
import type { LogLine, Worker, WorkerKind, WorkerState } from "@/lib/types"

const KIND: Record<WorkerKind, { title: string; hint: string }> = {
  queue: {
    title: "Queue worker",
    hint: "Processes queued jobs. The connection and queue come from the project's .env.",
  },
  schedule: {
    title: "Scheduler",
    hint: "Runs the project's schedule every minute — no cron or Task Scheduler entry needed.",
  },
  horizon: {
    title: "Horizon",
    hint: "Supervises its own queue workers, so it replaces the queue worker while it is on.",
  },
}

const STATE: Record<WorkerState, { label: string; dot: string; text: string }> = {
  stopped: { label: "stopped", dot: "bg-border", text: "text-muted-foreground" },
  starting: { label: "starting", dot: "bg-warning", text: "text-warning" },
  running: { label: "running", dot: "bg-success", text: "text-success" },
  backing_off: { label: "restarting", dot: "bg-warning", text: "text-warning" },
  failed: { label: "failed", dot: "bg-destructive", text: "text-destructive" },
}

const LIST_REFRESH_MS = 5000
const LOG_REFRESH_MS = 2000

export function ProjectWorkers({ projectId, name }: { projectId: string; name: string }) {
  const list = useProjects((s) => s.workers[projectId])
  const error = useProjects((s) => s.workersError[projectId])
  const load = useProjects((s) => s.loadWorkers)

  useEffect(() => {
    void load(projectId)
    const timer = setInterval(() => void load(projectId), LIST_REFRESH_MS)
    return () => clearInterval(timer)
  }, [projectId, load])

  if (!list) {
    return error ? (
      <div
        role="alert"
        className="flex items-center justify-between gap-3 rounded-lg border border-destructive/40 bg-destructive/10 px-3 py-2 text-[11.5px] text-foreground"
      >
        <span>Couldn't read the workers: {error}</span>
        <Button variant="secondary" size="xs" onClick={() => void load(projectId)}>
          Try again
        </Button>
      </div>
    ) : (
      <p className="text-[11.5px] text-muted-foreground" role="status">
        Reading workers…
      </p>
    )
  }

  return (
    <div className="flex flex-col gap-2">
      {list.map((w) => (
        <WorkerRow key={w.kind} worker={w} projectName={name} />
      ))}
      <p className="text-[11.5px] leading-relaxed text-muted-foreground">
        These apply right away — Save is not needed. A worker that is on starts
        with Kaarrot and is restarted whenever it exits, so{" "}
        <span className="font-mono">queue:restart</span> just brings it back
        with your latest code.
      </p>
    </div>
  )
}

function WorkerRow({ worker: w, projectName }: { worker: Worker; projectName: string }) {
  const pending = useProjects((s) => s.workerPending.includes(workerKey(w.projectId, w.kind)))
  const setEnabled = useProjects((s) => s.setWorkerEnabled)
  const setArgs = useProjects((s) => s.setWorkerArgs)
  const act = useProjects((s) => s.workerAction)
  const [showLog, setShowLog] = useState(false)
  const [argsDraft, setArgsDraft] = useState(w.extraArgs)
  const [argsFor, setArgsFor] = useState(w.extraArgs)
  const [argsError, setArgsError] = useState<string | null>(null)
  if (w.extraArgs !== argsFor) {
    setArgsFor(w.extraArgs)
    setArgsDraft(w.extraArgs)
  }

  const kind = KIND[w.kind]
  const state = STATE[w.state]
  const live = w.state !== "stopped" && w.state !== "failed"
  const canToggle = !pending && (w.blocked === null || w.enabled)

  const toggle = async (enabled: boolean) => {
    try {
      await setEnabled(w.projectId, w.kind, enabled)
    } catch (e) {
      toast.error(
        `Couldn't ${enabled ? "turn on" : "turn off"} the ${kind.title.toLowerCase()} of ${projectName}: ${String(e)}`,
      )
    }
  }

  const run = async (action: WorkerAction) => {
    try {
      await act(w.projectId, w.kind, action)
    } catch (e) {
      toast.error(`Couldn't ${action} the ${kind.title.toLowerCase()} of ${projectName}: ${String(e)}`)
    }
  }

  const saveArgs = async () => {
    const next = argsDraft.trim()
    if (next === w.extraArgs) {
      setArgsDraft(w.extraArgs)
      return
    }
    setArgsError(null)
    try {
      await setArgs(w.projectId, w.kind, next)
    } catch (e) {
      setArgsError(String(e))
    }
  }

  return (
    <div className="flex flex-col gap-2 rounded-xl border border-border bg-background/40 p-3">
      <div className="flex items-start gap-3">
        <div className="min-w-0 flex-1">
          <div className="flex items-center gap-2">
            <span className="text-[12.5px] font-semibold text-foreground">{kind.title}</span>
            <span
              className={cn("flex items-center gap-1 font-mono text-[10.5px] font-semibold", state.text)}
              role="status"
            >
              <span className={cn("size-1.5 rounded-full", state.dot)} aria-hidden />
              {state.label}
            </span>
            {w.state === "running" && w.uptimeSecs !== null ? (
              <span className="font-mono text-[10.5px] text-muted-foreground">
                up <b className="text-foreground">{fmtUptime(w.uptimeSecs)}</b>
              </span>
            ) : null}
            {w.restarts > 0 ? (
              <span
                className="font-mono text-[10.5px] text-muted-foreground"
                title="Restarts since it was last started"
              >
                ↻ {w.restarts}
              </span>
            ) : null}
          </div>
          <p className="mt-0.5 text-[11px] leading-snug text-muted-foreground">{kind.hint}</p>
        </div>
        <Switch
          checked={w.enabled}
          disabled={!canToggle}
          onCheckedChange={(v) => void toggle(v)}
          aria-label={`Keep the ${kind.title.toLowerCase()} of ${projectName} running`}
        />
      </div>

      {w.blocked ? (
        <p className="rounded-lg border border-warning/40 bg-warning/10 px-2.5 py-1.5 text-[11px] leading-relaxed text-foreground">
          {w.blocked}
        </p>
      ) : null}
      {/* The failure is usually the block itself once it has been refused at
          start — said once, in the note above. */}
      {w.lastError &&
      w.lastError !== w.blocked &&
      (w.state === "failed" || w.state === "backing_off") ? (
        <p className="rounded-lg border border-destructive/40 bg-destructive/10 px-2.5 py-1.5 text-[11px] leading-relaxed text-foreground">
          {w.lastError}
        </p>
      ) : null}

      <div
        title={w.command}
        className="truncate rounded-md bg-background px-2 py-1 font-mono text-[10.5px] text-muted-foreground"
      >
        {w.command}
      </div>

      <div className="flex items-center gap-1.5">
        <Input
          value={argsDraft}
          onChange={(e) => setArgsDraft(e.target.value)}
          onBlur={() => void saveArgs()}
          onKeyDown={(e) => {
            if (e.key === "Enter") void saveArgs()
            if (e.key === "Escape") setArgsDraft(w.extraArgs)
          }}
          placeholder={w.kind === "queue" ? "extra args, e.g. --queue=emails,default" : "extra args"}
          aria-label={`Extra arguments for the ${kind.title.toLowerCase()}`}
          aria-invalid={argsError !== null}
          disabled={pending}
          className="h-7 min-w-0 flex-1 font-mono text-[11px] md:text-[11px]"
        />
        {live ? (
          <>
            <Button
              variant="outline"
              size="icon-sm"
              title="Restart now"
              aria-label={`Restart the ${kind.title.toLowerCase()}`}
              disabled={pending}
              onClick={() => void run("restart")}
            >
              <RotateCw />
            </Button>
            <Button
              variant="outline"
              size="icon-sm"
              title="Stop now (it stays on, and starts again with Kaarrot)"
              aria-label={`Stop the ${kind.title.toLowerCase()}`}
              disabled={pending}
              onClick={() => void run("stop")}
            >
              <Square />
            </Button>
          </>
        ) : (
          <Button
            variant="outline"
            size="icon-sm"
            title="Start now, without keeping it on"
            aria-label={`Start the ${kind.title.toLowerCase()}`}
            disabled={pending || w.blocked !== null}
            onClick={() => void run("start")}
          >
            <Play />
          </Button>
        )}
        <Button
          variant={showLog ? "secondary" : "outline"}
          size="icon-sm"
          title={showLog ? "Hide the log" : "Show the log"}
          aria-label={`${showLog ? "Hide" : "Show"} the ${kind.title.toLowerCase()} log`}
          aria-pressed={showLog}
          onClick={() => setShowLog((v) => !v)}
        >
          <ScrollText />
        </Button>
      </div>
      {argsError ? (
        <p role="alert" className="text-[11px] leading-relaxed text-destructive">
          {argsError}
        </p>
      ) : null}

      {showLog ? <WorkerLog projectId={w.projectId} kind={w.kind} /> : null}
    </div>
  )
}

function WorkerLog({ projectId, kind }: { projectId: string; kind: WorkerKind }) {
  const [lines, setLines] = useState<LogLine[] | null>(null)
  const [error, setError] = useState<string | null>(null)

  useEffect(() => {
    let stale = false
    const read = async () => {
      try {
        const next = await workersApi.tail(projectId, kind, 60)
        if (!stale) {
          setLines(next)
          setError(null)
        }
      } catch (e) {
        if (!stale) setError(String(e))
      }
    }
    void read()
    const timer = setInterval(() => void read(), LOG_REFRESH_MS)
    return () => {
      stale = true
      clearInterval(timer)
    }
  }, [projectId, kind])

  if (error && lines === null) {
    return <p className="text-[11px] text-destructive">Couldn't read the log: {error}</p>
  }
  if (lines === null) {
    return (
      <p className="text-[11px] text-muted-foreground" role="status">
        Reading the log…
      </p>
    )
  }
  return (
    <LogStream
      lines={lines}
      showSource={false}
      emptyTitle="Nothing logged yet."
      emptyHint="Its output appears here once it has started."
      className="h-44 rounded-lg border border-border bg-background"
    />
  )
}
