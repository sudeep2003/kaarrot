import { NAV_ITEMS, SETTINGS_ITEM, type NavItem } from "@/lib/nav"
import { useUI } from "@/store/ui"
import { useServices } from "@/store/services"
import { useMail } from "@/store/mail"
import { useWatcher } from "@/store/watcher"
import { useSystem } from "@/store/system"
import { attentionCount, useDoctor } from "@/store/doctor"
import { cn } from "@/lib/utils"

function NavButton({
  item,
  badge,
}: {
  item: NavItem
  badge?: React.ReactNode
}) {
  const { view, setView } = useUI()
  const active = view === item.id
  const Icon = item.icon
  return (
    <button
      onClick={() => setView(item.id)}
      className={cn(
        "flex items-center gap-2.5 rounded-md px-2.5 py-[7px] text-left text-[12.5px] font-semibold transition-colors",
        active
          ? "bg-primary/15 text-primary"
          : "text-muted-foreground hover:bg-secondary hover:text-foreground",
      )}
    >
      <Icon className="size-[15px] shrink-0" />
      <span className="flex-1">{item.label}</span>
      {badge}
    </button>
  )
}

export function Sidebar() {
  const running = useServices((s) =>
    s.services.filter((x) => x.status === "running").length,
  )
  const servicesRead = useServices((s) => s.hydrated && !s.loading && s.error === null)
  const mailCount = useMail((s) => s.messages.length)
  const watcherOn = useWatcher((s) => s.enabled)
  const { metrics } = useSystem()
  const needsAttention = useDoctor((s) =>
    s.checkedAt ? attentionCount(s.findings) : 0,
  )
  const worstIsFailure = useDoctor((s) => s.findings.some((f) => f.severity === "fail"))

  const badges: Partial<Record<string, React.ReactNode>> = {
    services: servicesRead ? (
      <span className="font-mono text-[10px] text-success">{running}</span>
    ) : undefined,
    mail: mailCount ? (
      <span className="font-mono text-[10px] text-primary">{mailCount}</span>
    ) : undefined,
    watcher: (
      <span
        className={cn(
          "size-[7px] rounded-full",
          watcherOn ? "bg-success" : "bg-border",
        )}
      />
    ),
    doctor: needsAttention ? (
      <span
        className={cn(
          "font-mono text-[10px]",
          worstIsFailure ? "text-destructive" : "text-warning",
        )}
      >
        {needsAttention}
      </span>
    ) : undefined,
  }

  return (
    <nav className="flex w-[186px] flex-none flex-col gap-0.5 border-r border-border bg-sidebar p-2 pt-2.5">
      <div className="flex min-h-0 flex-1 flex-col gap-0.5 overflow-y-auto">
        {NAV_ITEMS.map((item) => (
          <NavButton key={item.id} item={item} badge={badges[item.id]} />
        ))}
      </div>

      {/* Null until the first host sample lands. The labels and the empty
          tracks hold the layout; the readouts stay blank rather than showing a
          load figure nothing has measured. */}
      <div className="mb-1.5 rounded-lg bg-secondary p-2.5" aria-busy={!metrics}>
        <div className="flex justify-between text-[10.5px] text-muted-foreground">
          <span>CPU</span>
          <span className="font-mono">{metrics ? `${metrics.cpu}%` : "—"}</span>
        </div>
        <div className="mt-1 mb-2 h-[3px] rounded-sm bg-border">
          {metrics ? (
            <div
              className="h-full rounded-sm bg-primary transition-[width] duration-700"
              style={{ width: `${metrics.cpu}%` }}
            />
          ) : null}
        </div>
        <div className="flex justify-between text-[10.5px] text-muted-foreground">
          <span>RAM</span>
          <span className="font-mono">
            {metrics ? `${metrics.ramUsed}/${metrics.ramTotal} GB` : "—"}
          </span>
        </div>
        <div className="mt-1 h-[3px] rounded-sm bg-border">
          {metrics && metrics.ramTotal > 0 ? (
            <div
              className="h-full rounded-sm bg-success transition-[width] duration-700"
              style={{ width: `${(metrics.ramUsed / metrics.ramTotal) * 100}%` }}
            />
          ) : null}
        </div>
      </div>

      <NavButton item={SETTINGS_ITEM} />
    </nav>
  )
}
