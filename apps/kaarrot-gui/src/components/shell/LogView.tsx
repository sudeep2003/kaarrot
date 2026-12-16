import { useCallback, useEffect, useRef, useState } from "react"
import { ArrowDown } from "lucide-react"
import { cn, fmtLogTime } from "@/lib/utils"
import type { LogLevel, LogLine } from "@/lib/types"

const LEVEL_STYLE: Record<
  LogLevel,
  { label: string; message: string; row: string }
> = {
  DEBUG: { label: "text-muted-foreground", message: "text-muted-foreground", row: "" },
  INFO: { label: "text-foreground/70", message: "text-foreground/85", row: "" },
  NOTICE: { label: "text-info", message: "text-foreground/85", row: "" },
  WARN: { label: "text-warning", message: "text-foreground", row: "bg-warning/[0.07]" },
  ERROR: {
    label: "text-destructive",
    message: "text-foreground",
    row: "bg-destructive/[0.09]",
  },
}

function LogRow({ line, showSource }: { line: LogLine; showSource: boolean }) {
  const style = LEVEL_STYLE[line.level]
  return (
    <div
      className={cn(
        "flex gap-3 rounded px-1.5 py-px transition-colors hover:bg-foreground/[0.04]",
        style.row,
      )}
    >
      {/* Full --muted, not a faded tint: the timestamp is data you read, and a
          dimmed one drops under 4.5:1 on the panel background. */}
      <time
        dateTime={line.time}
        title={line.time}
        className="shrink-0 tabular-nums text-muted-foreground"
      >
        {fmtLogTime(line.time)}
      </time>
      {showSource ? (
        <span className="w-[7ch] shrink-0 truncate text-muted-foreground">
          {line.svc}
        </span>
      ) : null}
      <span className={cn("w-[6ch] shrink-0 font-semibold", style.label)}>
        {line.level}
      </span>
      <span className={cn("min-w-0 flex-1 break-words whitespace-pre-wrap", style.message)}>
        {line.msg}
      </span>
    </div>
  )
}

export interface LogStreamProps {
  lines: LogLine[]
  showSource?: boolean
  filteredOut?: number
  onResetFilters?: () => void
  emptyTitle: string
  emptyHint?: string
  className?: string
}

export function LogStream({
  lines,
  showSource = true,
  filteredOut = 0,
  onResetFilters,
  emptyTitle,
  emptyHint,
  className,
}: LogStreamProps) {
  const viewport = useRef<HTMLDivElement>(null)
  const [following, setFollowing] = useState(true)

  const onScroll = useCallback(() => {
    const el = viewport.current
    if (!el) return
    setFollowing(el.scrollHeight - el.scrollTop - el.clientHeight < 24)
  }, [])

  useEffect(() => {
    const el = viewport.current
    if (!el || !following) return
    el.scrollTop = el.scrollHeight
  }, [lines, following])

  const jumpToLatest = useCallback(() => {
    const el = viewport.current
    if (el) el.scrollTop = el.scrollHeight
    setFollowing(true)
  }, [])

  return (
    <div className={cn("relative min-h-0", className)}>
      <div
        ref={viewport}
        onScroll={onScroll}
        role="log"
        aria-live="polite"
        aria-relevant="additions"
        className="h-full overflow-y-auto px-2 py-2 font-mono text-[11px] leading-[1.7] select-text"
      >
        {lines.length > 0 ? (
          lines.map((l, i) => (
            <LogRow key={`${l.time}-${i}`} line={l} showSource={showSource} />
          ))
        ) : filteredOut > 0 ? (
          <div className="px-1.5 py-2 text-muted-foreground">
            <p>
              {filteredOut} {filteredOut === 1 ? "line is" : "lines are"} hidden by the
              current filters.
            </p>
            {onResetFilters ? (
              <button
                onClick={onResetFilters}
                className="mt-1.5 font-semibold text-primary underline-offset-4 hover:underline"
              >
                Show every source and level
              </button>
            ) : null}
          </div>
        ) : (
          <div className="px-1.5 py-2 text-muted-foreground">
            <p className="text-foreground/70">{emptyTitle}</p>
            {emptyHint ? <p className="mt-1">{emptyHint}</p> : null}
          </div>
        )}
      </div>

      {/* Only offered when it would actually do something: detached, with a
          tail to return to. */}
      {!following && lines.length > 0 ? (
        <button
          onClick={jumpToLatest}
          className="absolute inset-x-0 bottom-2 mx-auto flex w-fit animate-[fadeIn_150ms_ease-out] items-center gap-1.5 rounded-full border border-border bg-popover px-2.5 py-1 text-[11px] font-semibold text-foreground shadow-[var(--shadow-pop)] hover:border-primary"
        >
          <ArrowDown className="size-3" />
          Jump to latest
        </button>
      ) : null}
    </div>
  )
}
