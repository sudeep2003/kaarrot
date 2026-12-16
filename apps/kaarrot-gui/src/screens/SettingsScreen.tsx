import { toast } from "sonner"
import { Button } from "@/components/ui/button"
import { Switch } from "@/components/ui/switch"
import { Skeleton } from "@/components/ui/skeleton"
import { Panel, ScreenHeader } from "@/components/shell/Panel"
import { useSettings } from "@/store/settings"
import { useUI } from "@/store/ui"
import { useUpdates } from "@/store/updates"
import { diagnostics, type UpdateStatus } from "@/lib/ipc"
import { cn } from "@/lib/utils"

interface ToggleRow {
  label: string
  desc?: string
  note?: string
  checked: boolean
  onCheckedChange: (v: boolean) => void
}

export function SettingsScreen() {
  const binaries = useSettings((s) => s.binaries)
  const binariesLoading = useSettings((s) => s.binariesLoading)
  const binariesError = useSettings((s) => s.binariesError)
  const version = useSettings((s) => s.version)
  const theme = useUI((s) => s.theme)
  const toggleTheme = useUI((s) => s.toggleTheme)
  const setFirstRunOpen = useUI((s) => s.setFirstRunOpen)
  const removeBinary = useSettings((s) => s.removeBinary)

  const confirmRemove = (id: string, label: string) =>
    useUI.getState().openModal({
      kind: "confirm",
      text: `Remove ${label}? Its folder is deleted from Kaarrot's data. You can install it again from Install components.`,
      confirmLabel: "Remove",
      onConfirm: () => {
        void removeBinary(id).then(
          () => toast.success(`Removed ${label}`),
          (e: unknown) => toast.error(String(e)),
        )
      },
    })

  const noop = () => {}

  const toggleRows: ToggleRow[] = [
    {
      label: "Start on system boot",
      note: "Not available yet — Kaarrot only runs when you open it. Nothing is registered to start at login.",
      checked: false,
      onCheckedChange: noop,
    },
    {
      label: "Notifications",
      note: "Not available yet — Kaarrot never raises a Windows notification. The messages inside the app are unaffected.",
      checked: false,
      onCheckedChange: noop,
    },
    {
      label: "Crash guard",
      desc: "Auto-restart services that crash",
      note: "Always on. A service that exits without being asked to is restarted, with a wait between attempts, until it stays up or a few tries have failed. Turning it off isn't available yet.",
      checked: true,
      onCheckedChange: noop,
    },
    {
      label: "Light theme",
      checked: theme === "light",
      onCheckedChange: () => toggleTheme(),
    },
  ]

  const openLogFolder = async () => {
    try {
      await diagnostics.openPath(await diagnostics.logDir())
    } catch (e) {
      toast.error(`Kaarrot couldn't open its log folder: ${String(e)}`)
    }
  }

  return (
    <div className="min-h-0 flex-1 overflow-y-auto px-[18px] py-3.5">
      <div className="mb-3">
        <ScreenHeader title="Settings" />
      </div>

      <div className="flex flex-wrap items-start gap-3">
        {/* Left column */}
        <div className="flex flex-[1.4_1_340px] flex-col gap-3">
          <Panel>
            <div className="mb-2.5 text-[13px] font-bold">General</div>
            {toggleRows.map((r) => {
              const inert = r.note !== undefined
              const noteId = `${r.label.toLowerCase().replace(/\s+/g, "-")}-note`
              return (
                <div
                  key={r.label}
                  className="flex items-start gap-2.5 border-b border-border py-2 last:border-0"
                >
                  <div className="min-w-0 flex-1">
                    <div
                      className={cn(
                        "text-[12.5px] font-semibold",
                        inert ? "text-foreground/70" : "text-foreground",
                      )}
                    >
                      {r.label}
                    </div>
                    {r.desc ? (
                      <div className="truncate text-[10.5px] text-muted-foreground">
                        {r.desc}
                      </div>
                    ) : null}
                    {r.note ? (
                      <div
                        id={noteId}
                        className="mt-0.5 text-[10.5px] leading-relaxed text-muted-foreground"
                      >
                        {r.note}
                      </div>
                    ) : null}
                  </div>
                  <Switch
                    checked={r.checked}
                    onCheckedChange={r.onCheckedChange}
                    disabled={inert}
                    aria-label={r.label}
                    aria-describedby={inert ? noteId : undefined}
                    className="mt-0.5"
                  />
                </div>
              )
            })}
          </Panel>

          <UpdatesPanel version={version} />

          <Panel>
            <div className="mb-2 text-[13px] font-bold">About</div>
            <div className="text-[11.5px] leading-[1.8] text-muted-foreground">
              <div>
                {version ? `Kaarrot ${version}` : "Kaarrot"} — Fresh PHP
                Development
              </div>
              <div>Windows · Tauri 2 · React 19</div>
            </div>
            <Button
              variant="secondary"
              size="sm"
              className="mt-2.5"
              onClick={() => void openLogFolder()}
            >
              Open log folder
            </Button>
          </Panel>
        </div>

        {/* Right column */}
        <div className="flex-[1_1_260px]">
          <Panel>
            <div className="mb-2.5 flex items-center gap-2">
              <div className="text-[13px] font-bold">Installed binaries</div>
              <div className="flex-1" />
              <Button variant="secondary" size="sm" onClick={() => setFirstRunOpen(true)}>
                Install components
              </Button>
            </div>

            {binariesLoading ? (
              <div className="flex flex-col gap-1.5" aria-busy>
                <Skeleton className="h-9 rounded-lg" />
                <Skeleton className="h-9 rounded-lg" />
                <Skeleton className="h-9 rounded-lg" />
              </div>
            ) : binariesError ? (
              <div className="rounded-lg border border-destructive/40 bg-destructive/10 px-3.5 py-3">
                <p className="text-[12.5px] font-semibold text-foreground">
                  Kaarrot couldn't read the installed binaries.
                </p>
                <p className="mt-1 text-[11.5px] text-muted-foreground">
                  {binariesError}
                </p>
              </div>
            ) : binaries.length === 0 ? (
              <div className="rounded-lg border border-dashed border-border px-3.5 py-3">
                <p className="text-[12.5px] font-semibold text-foreground/70">
                  Nothing installed yet
                </p>
                <p className="mt-1.5 text-[11.5px] leading-relaxed text-muted-foreground">
                  Install PHP, a web server and a database to start serving sites.
                </p>
              </div>
            ) : (
              <div className="flex flex-col gap-1.5">
                {binaries.map((b) => (
                  <div
                    key={b.name}
                    className="flex items-center gap-2.5 rounded-lg border border-border bg-secondary px-2.5 py-2"
                  >
                    <span className="size-[7px] shrink-0 rounded-full bg-success" />
                    <span className="font-mono text-[12px] font-bold whitespace-nowrap text-foreground">
                      {b.name}
                    </span>
                    <span className="min-w-0 flex-1 truncate font-mono text-[10.5px] text-muted-foreground">
                      {b.meta}
                    </span>
                    <Button
                      variant="ghost"
                      size="sm"
                      className="text-destructive hover:text-destructive"
                      onClick={() => confirmRemove(b.id, b.name)}
                    >
                      Remove
                    </Button>
                  </div>
                ))}
              </div>
            )}
          </Panel>
        </div>
      </div>
    </div>
  )
}

function checkedWhen(ms: number): string {
  return new Date(ms).toLocaleString([], { dateStyle: "medium", timeStyle: "short" })
}

function headline(s: UpdateStatus): string {
  if (s.target) return `Kaarrot ${s.target} is available.`
  if (s.aheadOfStable) return "You're running a pre-release newer than the latest stable."
  if (s.checkedAt === null) return "Not checked yet."
  if (s.latestStable === null && s.latestEdge === null) {
    return "No release information is available yet."
  }
  return "You're up to date."
}

function UpdatesPanel({ version }: { version: string | null }) {
  const status = useUpdates((s) => s.status)
  const loading = useUpdates((s) => s.loading)
  const loadError = useUpdates((s) => s.loadError)
  const checking = useUpdates((s) => s.checking)
  const checkError = useUpdates((s) => s.checkError)
  const unreachable = useUpdates((s) => s.unreachable)
  const checkNow = useUpdates((s) => s.checkNow)

  return (
    <Panel>
      <div className="mb-2.5 flex items-center gap-2">
        <div className="text-[13px] font-bold">Updates</div>
        <span className="font-mono text-[11px] text-muted-foreground">
          {version ? `v${version}` : "version unknown"}
        </span>
        <Button
          variant="secondary"
          size="sm"
          className="ml-auto"
          disabled={checking || loading}
          onClick={() => void checkNow()}
        >
          {checking ? "Checking…" : "Check now"}
        </Button>
      </div>

      {loading ? (
        <div className="flex flex-col gap-1.5">
          <Skeleton className="h-4 w-48" />
          <Skeleton className="h-3 w-36" />
        </div>
      ) : status ? (
        <div>
          <div className="text-[12.5px] font-semibold text-foreground">{headline(status)}</div>
          <div className="mt-0.5 text-[10.5px] text-muted-foreground">
            {status.channel === "edge" ? "Edge channel" : "Stable channel"}
            {status.checkedAt !== null ? ` · checked ${checkedWhen(status.checkedAt)}` : ""}
          </div>
          {status.target && status.blockedReason ? (
            <p className="mt-1.5 text-[11px] leading-relaxed text-muted-foreground">
              Can't be installed from here: {status.blockedReason}
            </p>
          ) : null}
        </div>
      ) : loadError ? (
        <p className="text-[11.5px] text-destructive">
          Couldn't read the last update check: {loadError}
        </p>
      ) : null}

      {unreachable ? (
        <p className="mt-1.5 text-[11px] leading-relaxed text-warning">
          {status?.checkedAt == null
            ? "Couldn't reach the update server, and no earlier check has reached it either."
            : "Couldn't reach the update server — this is the result of the last check that did."}
        </p>
      ) : null}
      {checkError ? (
        <p className="mt-1.5 text-[11.5px] text-destructive">The check failed: {checkError}</p>
      ) : null}
    </Panel>
  )
}
