import { useState } from "react"
import { Copy, FolderOpen, Pause, Play, ScrollText, Trash2 } from "lucide-react"
import { toast } from "sonner"
import { Button } from "@/components/ui/button"
import {
  Popover,
  PopoverContent,
  PopoverDescription,
  PopoverHeader,
  PopoverTitle,
  PopoverTrigger,
} from "@/components/ui/popover"
import { Skeleton } from "@/components/ui/skeleton"
import { ScreenHeader } from "@/components/shell/Panel"
import { LogStream } from "@/components/shell/LogView"
import { useLogs, visibleLines } from "@/store/logs"
import { cn } from "@/lib/utils"
import { LOG_LEVELS, levelRank } from "@/lib/types"
import type { LogLevel } from "@/lib/types"

function sourceChipClass(active: boolean): string {
  return cn(
    "rounded-full border px-2.5 py-1 font-mono text-[11px] font-semibold whitespace-nowrap transition-colors",
    active
      ? "border-border bg-secondary text-foreground hover:border-primary/60"
      : "border-dashed border-border bg-transparent text-muted-foreground hover:text-foreground",
  )
}

const LEVEL_TINT: Record<LogLevel, string> = {
  DEBUG: "text-muted-foreground",
  INFO: "text-foreground/70",
  NOTICE: "text-info",
  WARN: "text-warning",
  ERROR: "text-destructive",
}

function LevelThreshold({
  minLevel,
  onChange,
}: {
  minLevel: LogLevel
  onChange: (l: LogLevel) => void
}) {
  const floor = levelRank(minLevel)
  return (
    <div
      role="group"
      aria-label="Minimum log level"
      className="flex items-center gap-1 rounded-full border border-border bg-secondary p-0.5"
    >
      <span className="pl-1.5 font-mono text-[11px] font-semibold text-muted-foreground">
        ≥
      </span>
      {LOG_LEVELS.map((level) => {
        const included = levelRank(level) >= floor
        const isFloor = level === minLevel
        return (
          <button
            key={level}
            onClick={() => onChange(level)}
            aria-pressed={isFloor}
            title={`Show ${level} and above`}
            className={cn(
              "rounded-full px-2 py-0.5 font-mono text-[11px] font-semibold transition-colors",
              included ? LEVEL_TINT[level] : "text-muted-foreground",
              included && "bg-background",
              isFloor && "ring-1 ring-primary",
              !included && "hover:text-foreground",
            )}
          >
            {level}
          </button>
        )
      })}
    </div>
  )
}

function DaemonLogPopover() {
  const [open, setOpen] = useState(false)
  const logDir = useLogs((s) => s.logDir)
  const loading = useLogs((s) => s.logDirLoading)
  const error = useLogs((s) => s.logDirError)
  const loadLogDir = useLogs((s) => s.loadLogDir)
  const openLogDir = useLogs((s) => s.openLogDir)

  const copyPath = async () => {
    if (!logDir) return
    try {
      await navigator.clipboard.writeText(logDir)
      toast.success("Log folder path copied")
    } catch {
      toast.error("Could not copy the path to the clipboard")
    }
  }

  return (
    <Popover
      open={open}
      onOpenChange={(next) => {
        setOpen(next)
        if (next) void loadLogDir()
      }}
    >
      <PopoverTrigger
        title="Kaarrot's own daemon log"
        className={cn(
          "inline-flex h-8 shrink-0 items-center justify-center gap-1.5 rounded-lg border border-transparent bg-secondary px-2.5 text-sm font-medium whitespace-nowrap text-secondary-foreground transition-all outline-none select-none",
          "hover:bg-[color-mix(in_oklch,var(--secondary),var(--foreground)_5%)] focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/50",
        )}
      >
        <ScrollText className="size-3.5" />
        Daemon log
      </PopoverTrigger>
      <PopoverContent align="end" className="w-80">
        <PopoverHeader>
          <PopoverTitle>Daemon log</PopoverTitle>
          <PopoverDescription className="text-[11.5px] leading-relaxed">
            Kaarrot's own rolling log, separate from the service output above. Check
            it when a service never got far enough to log anything itself.
          </PopoverDescription>
        </PopoverHeader>

        {loading ? (
          <div className="flex flex-col gap-1.5" aria-busy="true">
            <Skeleton className="h-4 w-full" />
            <Skeleton className="h-4 w-2/3" />
          </div>
        ) : error ? (
          <p className="rounded-lg border border-destructive/30 bg-destructive/10 px-2.5 py-2 text-[11.5px] leading-relaxed text-destructive">
            {error}
          </p>
        ) : logDir ? (
          <>
            <code className="block rounded-lg border border-border bg-background px-2.5 py-2 font-mono text-[11px] leading-relaxed break-all select-text">
              {logDir}
            </code>
            <div className="flex gap-2">
              <Button variant="secondary" size="sm" className="flex-1" onClick={() => void copyPath()}>
                <Copy /> Copy path
              </Button>
              <Button
                variant="secondary"
                size="sm"
                className="flex-1"
                onClick={() => void openLogDir()}
              >
                <FolderOpen /> Open folder
              </Button>
            </div>
          </>
        ) : null}
      </PopoverContent>
    </Popover>
  )
}

export function LogsScreen() {
  const lines = useLogs((s) => s.lines)
  const sources = useLogs((s) => s.sources)
  const filters = useLogs((s) => s.filters)
  const minLevel = useLogs((s) => s.minLevel)
  const paused = useLogs((s) => s.paused)
  const toggleFilter = useLogs((s) => s.toggleFilter)
  const setMinLevel = useLogs((s) => s.setMinLevel)
  const togglePause = useLogs((s) => s.togglePause)
  const clear = useLogs((s) => s.clear)

  const visible = visibleLines(lines, filters, minLevel)
  const errors = lines.filter((l) => l.level === "ERROR").length

  const resetFilters = () => {
    setMinLevel("DEBUG")
    for (const src of sources) if (!filters[src]) toggleFilter(src)
  }

  const subtitle =
    lines.length === 0
      ? "waiting for output"
      : `${lines.length.toLocaleString()} ${lines.length === 1 ? "line" : "lines"}${
          errors > 0 ? ` · ${errors} ${errors === 1 ? "error" : "errors"}` : ""
        }`

  return (
    <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
      <div className="flex-none px-[18px] pt-3.5 pb-2.5">
        <ScreenHeader
          title="Logs"
          subtitle={
            <span className={cn(errors > 0 && "text-destructive")}>{subtitle}</span>
          }
        >
          <DaemonLogPopover />
          <Button variant="secondary" onClick={togglePause}>
            {paused ? <Play className="size-3.5" /> : <Pause className="size-3.5" />}
            {paused ? "Resume" : "Pause"}
          </Button>
          <Button variant="secondary" onClick={clear}>
            <Trash2 className="size-3.5" />
            Clear
          </Button>
        </ScreenHeader>
      </div>

      {/* Filter bar on its own row: the header was already carrying the actions,
          and sources + severity together overflow it at any usable width. */}
      <div className="flex flex-none flex-wrap items-center gap-x-4 gap-y-2 px-[18px] pb-2.5">
        <div
          role="group"
          aria-label="Log sources"
          className="flex flex-wrap items-center gap-1.5"
        >
          {sources.map((src) => (
            <button
              key={src}
              onClick={() => toggleFilter(src)}
              aria-pressed={filters[src]}
              title={filters[src] ? `Hide ${src} lines` : `Show ${src} lines`}
              className={sourceChipClass(filters[src] ?? false)}
            >
              {src}
            </button>
          ))}
        </div>
        <LevelThreshold minLevel={minLevel} onChange={setMinLevel} />
      </div>

      <div className="min-h-0 flex-1 px-[18px] pb-4">
        <LogStream
          lines={visible}
          filteredOut={lines.length - visible.length}
          onResetFilters={resetFilters}
          emptyTitle={paused ? "Paused — new lines are being dropped." : "No output yet."}
          emptyHint={
            paused
              ? "Resume to start collecting service output again."
              : "Start a service and its output streams in here live."
          }
          className="h-full rounded-xl border border-border bg-background"
        />
      </div>
    </div>
  )
}
