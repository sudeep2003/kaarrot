import { Badge } from "@/components/ui/badge"
import { Spinner } from "@/components/ui/spinner"
import { cn } from "@/lib/utils"
import type { PhpExtension } from "@/lib/types"

export function ExtensionChip({
  ext,
  version,
  busy,
  onToggle,
}: {
  ext: PhpExtension
  version: string
  busy: boolean
  onToggle: (name: string, on: boolean) => void
}) {
  const locked = ext.locked !== null
  const failed = ext.on && !ext.loaded
  return (
    <button
      type="button"
      role="switch"
      aria-checked={ext.on}
      aria-label={`${ext.name} for PHP ${version}`}
      title={ext.locked ?? (ext.on ? `Switch ${ext.name} off` : `Switch ${ext.name} on`)}
      disabled={busy || locked}
      onClick={() => onToggle(ext.name, !ext.on)}
      data-state={ext.on ? "checked" : "unchecked"}
      className={cn(
        "flex items-center gap-2 rounded-lg border border-border bg-secondary px-2.5 py-1.5 text-left transition-colors outline-none",
        "hover:border-primary/50 focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/50",
        "disabled:cursor-not-allowed disabled:opacity-60",
      )}
    >
      <span className="min-w-0 flex-1 truncate font-mono text-[12px] font-semibold">{ext.name}</span>
      {ext.zend ? <Badge variant="secondary">zend</Badge> : null}
      {failed ? (
        <Badge variant="destructive" title="On in php.ini, but PHP didn't load it">
          not loaded
        </Badge>
      ) : null}
      {busy ? <Spinner className="size-3.5" /> : null}
      {/* The state pill: drawn like the Switch control, but inert — the button
          around it is the control. */}
      <span
        aria-hidden
        data-slot="switch"
        className={cn(
          "relative inline-flex h-[18.4px] w-[32px] shrink-0 items-center rounded-full border border-transparent transition-all",
          ext.on ? "bg-primary" : "bg-input dark:bg-input/80",
        )}
      >
        <span
          className={cn(
            "block size-4 rounded-full bg-background transition-transform",
            ext.on ? "translate-x-[calc(100%-2px)] dark:bg-primary-foreground" : "translate-x-0 dark:bg-foreground",
          )}
        />
      </span>
    </button>
  )
}
