import { useEffect, useMemo } from "react"
import { Bug, Loader2, RadioTower, Trash2 } from "lucide-react"

import { Badge } from "@/components/ui/badge"
import { Button } from "@/components/ui/button"
import {
  Empty,
  EmptyDescription,
  EmptyHeader,
  EmptyMedia,
  EmptyTitle,
} from "@/components/ui/empty"
import { Switch } from "@/components/ui/switch"
import { Panel, ScreenHeader, Unavailable } from "@/components/shell/Panel"
import type { DumpEvent } from "@/lib/ipc"
import { cn } from "@/lib/utils"
import {
  groupByRequest,
  useDebug,
  XDEBUG_MANAGED,
  type DumpGroup,
} from "@/store/debug"
import { useUI } from "@/store/ui"

function clockTime(tsMs: number): string {
  const d = new Date(tsMs)
  const pad = (n: number, w = 2) => String(n).padStart(w, "0")
  return `${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}.${pad(
    d.getMilliseconds(),
    3,
  )}`
}

function isRecord(v: unknown): v is Record<string, unknown> {
  return typeof v === "object" && v !== null && !Array.isArray(v)
}

function pretty(value: unknown): string {
  try {
    return JSON.stringify(value, null, 2) ?? String(value)
  } catch {
    return String(value)
  }
}

const LEVEL_STYLES: Record<string, string> = {
  error: "text-destructive",
  warning: "text-warning",
  deprecated: "text-warning",
  notice: "text-muted-foreground",
}

function DumpRow({ event }: { event: DumpEvent }) {
  const payload = isRecord(event.payload) ? event.payload : {}
  const file = typeof payload.file === "string" ? payload.file : ""
  const line = typeof payload.line === "number" ? payload.line : 0
  const values = Array.isArray(payload.values) ? payload.values : []

  return (
    <div className="px-3.5 py-2.5">
      <div className="flex items-baseline gap-2">
        <Badge variant="default">dump</Badge>
        <span className="font-mono text-[11px] text-muted-foreground">
          {clockTime(event.tsMs)}
        </span>
        {file ? (
          <span className="min-w-0 flex-1 truncate text-right font-mono text-[11px] text-muted-foreground">
            {file}
            {line ? `:${line}` : ""}
          </span>
        ) : null}
      </div>
      <div className="mt-1.5 flex flex-col gap-1.5">
        {values.map((entry, i) => {
          const record = isRecord(entry) ? entry : {}
          const type = typeof record.type === "string" ? record.type : "value"
          return (
            <div key={i} className="rounded-lg bg-muted/40 p-2">
              <div className="mb-1 font-mono text-[10.5px] text-primary">{type}</div>
              <pre className="m-0 overflow-x-auto font-mono text-[11.5px] leading-[1.6] whitespace-pre-wrap text-foreground select-text">
                {pretty(record.value)}
              </pre>
            </div>
          )
        })}
      </div>
    </div>
  )
}

function LogRow({ event }: { event: DumpEvent }) {
  const payload = isRecord(event.payload) ? event.payload : {}
  const level = typeof payload.level === "string" ? payload.level : "notice"
  const message = typeof payload.message === "string" ? payload.message : ""
  const file = typeof payload.file === "string" ? payload.file : ""
  const line = typeof payload.line === "number" ? payload.line : 0

  return (
    <div className="px-3.5 py-2.5">
      <div className="flex items-baseline gap-2">
        <Badge variant={level === "error" ? "destructive" : "outline"}>
          {payload.fatal === true ? "fatal" : level}
        </Badge>
        <span className="font-mono text-[11px] text-muted-foreground">
          {clockTime(event.tsMs)}
        </span>
      </div>
      <p
        className={cn(
          "mt-1.5 font-mono text-[11.5px] leading-[1.6] break-words select-text",
          LEVEL_STYLES[level] ?? "text-foreground",
        )}
      >
        {message}
      </p>
      {file ? (
        <p className="mt-1 font-mono text-[10.5px] text-muted-foreground">
          {file}
          {line ? `:${line}` : ""}
        </p>
      ) : null}
    </div>
  )
}

function RequestGroup({ group }: { group: DumpGroup }) {
  const rows = group.events.filter((e) => e.category !== "request")
  const s = group.summary

  return (
    <Panel className="p-0">
      <div className="flex flex-wrap items-baseline gap-x-2.5 gap-y-1 border-b border-border px-3.5 py-2.5">
        {s?.method ? (
          <Badge variant="secondary" className="font-mono">
            {s.method}
          </Badge>
        ) : null}
        <span className="min-w-0 max-w-full truncate font-mono text-[12px] font-semibold text-foreground">
          {group.site || "unknown host"}
          {s?.uri ?? ""}
        </span>
        <div className="flex-1" />
        {s?.status !== null && s?.status !== undefined ? (
          <span
            className={cn(
              "font-mono text-[11px]",
              s.status >= 500
                ? "text-destructive"
                : s.status >= 400
                  ? "text-warning"
                  : "text-success",
            )}
          >
            {s.status}
          </span>
        ) : null}
        {s?.durationMs !== null && s?.durationMs !== undefined ? (
          <span className="font-mono text-[11px] text-muted-foreground">
            {s.durationMs.toFixed(1)} ms
          </span>
        ) : null}
        <span className="font-mono text-[11px] text-muted-foreground">
          {clockTime(group.tsMs)}
        </span>
      </div>
      <div className="divide-y divide-border">
        {rows.map((event) => (
          <div key={event.id}>
            {event.category === "dump" ? (
              <DumpRow event={event} />
            ) : (
              <LogRow event={event} />
            )}
          </div>
        ))}
      </div>
    </Panel>
  )
}

export function DebugScreen() {
  const xdebugEnabled = useDebug((s) => s.xdebugEnabled)
  const loading = useDebug((s) => s.loading)
  const error = useDebug((s) => s.error)
  const toggleXdebug = useDebug((s) => s.toggleXdebug)
  const xdebugMissingFor = useDebug((s) => s.xdebugMissingFor)
  const xdebugPending = useDebug((s) => s.xdebugPending)
  const xdebugTarget = useDebug((s) => s.xdebugTarget)
  const xdebugPhase = useDebug((s) => s.xdebugPhase)

  const capture = useDebug((s) => s.capture)
  const events = useDebug((s) => s.events)
  const dumpsLoading = useDebug((s) => s.dumpsLoading)
  const dumpsError = useDebug((s) => s.dumpsError)
  const capturePending = useDebug((s) => s.capturePending)
  const startCapturePolling = useDebug((s) => s.startCapturePolling)
  const stopCapturePolling = useDebug((s) => s.stopCapturePolling)
  const toggleCapture = useDebug((s) => s.toggleCapture)
  const clearDumps = useDebug((s) => s.clearDumps)

  const setView = useUI((s) => s.setView)

  useEffect(() => {
    startCapturePolling()
    return () => stopCapturePolling()
  }, [startCapturePolling, stopCapturePolling])

  const groups = useMemo(() => groupByRequest(events), [events])

  const captureOn = capture?.enabled === true
  const scriptPath = capture?.scriptPath ?? ""

  return (
    <div className="min-h-0 flex-1 overflow-y-auto px-[18px] py-3.5">
      <div className="mb-3">
        <ScreenHeader
          title="Debug"
          subtitle={
            captureOn && capture?.listening
              ? `capturing on ${capture.endpoint}`
              : undefined
          }
        >
          <Bug className="size-4 text-muted-foreground" />
        </ScreenHeader>
      </div>

      <div className="flex flex-col gap-3">
        <Panel>
          <div className="mb-2.5 flex items-center gap-2 text-[13px] font-bold">
            <RadioTower className="size-3.5 text-muted-foreground" />
            Live request capture
          </div>
          <div className="flex flex-wrap items-center gap-3">
            <div className="min-w-[240px] flex-1">
              <div className="text-[12.5px]">
                Capture is{" "}
                <span
                  className={cn(
                    "font-semibold",
                    captureOn ? "text-success" : "text-muted-foreground",
                  )}
                >
                  {/* Before the first status read the answer is not known, and
                      saying "off" would be a guess the switch then contradicts. */}
                  {capture === null ? "…" : captureOn ? "on" : "off"}
                </span>
                .
              </div>
              <div className="mt-1 text-[11.5px] leading-relaxed text-muted-foreground">
                When on, Kaarrot prepends a small helper to every PHP request. Call{" "}
                <span className="font-mono text-foreground">
                  kaarrot_dump($value)
                </span>{" "}
                anywhere in your code and the value shows up below, grouped by the
                request that produced it — along with any notices, warnings and
                fatals PHP raised.
              </div>
              {captureOn && capture?.phpRunning === false ? (
                <p className="mt-1.5 text-[11.5px] text-warning">
                  PHP isn't running, so nothing is being served to capture from.
                </p>
              ) : null}
            </div>
            <div className="flex items-center gap-2">
              {capturePending ? (
                <Loader2 className="size-3.5 animate-spin text-muted-foreground" />
              ) : null}
              <Switch
                checked={captureOn}
                disabled={capture === null || capturePending}
                onCheckedChange={() => void toggleCapture()}
                aria-label="Toggle live request capture"
              />
            </div>
          </div>
          {captureOn && scriptPath ? (
            <p className="mt-2.5 font-mono text-[10.5px] break-all text-muted-foreground">
              auto_prepend_file = {scriptPath}
            </p>
          ) : null}
          {dumpsError ? (
            <p className="mt-2.5 text-[11.5px] text-destructive">
              Kaarrot couldn't reach the capture buffer: {dumpsError}
            </p>
          ) : null}
        </Panel>

        <div className="flex items-center gap-2.5">
          <div className="text-[13px] font-bold">Captured requests</div>
          {groups.length > 0 ? (
            <Badge variant="outline">{groups.length}</Badge>
          ) : null}
          <div className="flex-1" />
          <Button
            variant="ghost"
            size="sm"
            disabled={events.length === 0}
            onClick={() => void clearDumps()}
          >
            <Trash2 />
            Clear
          </Button>
        </div>

        {dumpsLoading && groups.length === 0 ? (
          <Panel className="grid place-items-center py-10 text-[12.5px] text-muted-foreground">
            <span className="flex items-center gap-2">
              <Loader2 className="size-3.5 animate-spin" />
              Loading…
            </span>
          </Panel>
        ) : groups.length === 0 ? (
          <Panel className="p-0">
            <Empty className="border-0">
              <EmptyHeader>
                <EmptyMedia variant="icon">
                  <RadioTower />
                </EmptyMedia>
                <EmptyTitle>Nothing captured yet</EmptyTitle>
                <EmptyDescription>
                  {captureOn
                    ? "Load one of your sites and call kaarrot_dump($value) — whatever it captures lands here within a second or two."
                    : "Turn on live request capture above, then load one of your sites."}
                </EmptyDescription>
              </EmptyHeader>
            </Empty>
          </Panel>
        ) : (
          <div className="flex flex-col gap-2.5">
            {groups.map((group) => (
              <RequestGroup key={group.requestId} group={group} />
            ))}
          </div>
        )}

        <Panel>
          <div className="mb-2.5 text-[13px] font-bold">Xdebug</div>
          <div className="flex flex-wrap items-center gap-3">
            <div className="min-w-[220px] flex-1">
              <div className="text-[12.5px]">
                The step debugger is{" "}
                <span
                  className={cn(
                    "font-semibold",
                    xdebugPending
                      ? "text-muted-foreground"
                      : xdebugEnabled
                        ? "text-success"
                        : "text-muted-foreground",
                  )}
                >
                  {/* "on" only once the daemon has said so: the extension is
                      downloaded first, and the screen used to claim "on" for
                      the whole of that download. */}
                  {xdebugPending
                    ? xdebugTarget
                      ? "being turned on"
                      : "being turned off"
                    : xdebugEnabled
                      ? "on"
                      : "off"}
                </span>
                .
              </div>
              <div className="mt-1 text-[11.5px] leading-relaxed text-muted-foreground">
                When on, Kaarrot writes an Xdebug config with modes{" "}
                <span className="font-mono">
                  {XDEBUG_MANAGED.modes.join(",")}
                </span>{" "}
                connecting back to{" "}
                <span className="font-mono">
                  {XDEBUG_MANAGED.clientHost}:{XDEBUG_MANAGED.clientPort}
                </span>
                . Point your editor's listener at that port.
              </div>
            </div>
            <Button
              variant={xdebugEnabled ? "secondary" : "default"}
              disabled={loading || xdebugPending}
              aria-busy={xdebugPending}
              onClick={() => void toggleXdebug()}
            >
              {xdebugPending ? <Loader2 className="animate-spin" /> : null}
              {xdebugPending
                ? `${xdebugPhase ?? "Working"}…`
                : xdebugEnabled
                  ? "Turn off Xdebug"
                  : "Turn on Xdebug"}
            </Button>
          </div>
          {error ? (
            <p className="mt-2.5 text-[11.5px] text-destructive">
              Kaarrot couldn't change the Xdebug setting: {error}
            </p>
          ) : null}
          {/* The toggle is global but the extension is per PHP version: a
              version it could not be installed for runs its sites without the
              debugger, which "on" alone would hide. */}
          {xdebugEnabled && xdebugMissingFor.length > 0 ? (
            <p className="mt-2.5 text-[11.5px] leading-relaxed text-warning">
              Xdebug couldn't be installed for PHP {xdebugMissingFor.join(", ")}, so sites on{" "}
              {xdebugMissingFor.length === 1 ? "that version" : "those versions"} run without it.
              Turn Xdebug off and on again to retry.
            </p>
          ) : null}
        </Panel>

        <Panel>
          <div className="mb-2.5 text-[13px] font-bold">Mail interception</div>
          <div className="flex flex-wrap items-center gap-3">
            <p className="min-w-[220px] flex-1 text-[11.5px] leading-relaxed text-muted-foreground">
              Mail your projects send is caught locally instead of being
              delivered. Nothing leaves this machine.
            </p>
            <Button onClick={() => setView("mail")}>Open inbox</Button>
          </div>
        </Panel>

        <Panel>
          <div className="mb-2.5 text-[13px] font-bold">Query profiler</div>
          <Unavailable title="SQL queries aren't captured yet">
            Capturing queries means intercepting them as they run, which needs
            either a compiled PHP extension or per-framework hooks — neither of
            which Kaarrot has. Rather than show an empty tab, there isn't one.
            Use the dumps above, or step through in your editor with Xdebug.
          </Unavailable>
        </Panel>
      </div>
    </div>
  )
}
