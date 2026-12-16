import { useEffect, useState } from "react"
import { toast } from "sonner"
import { Button } from "@/components/ui/button"
import { Badge } from "@/components/ui/badge"
import { Skeleton } from "@/components/ui/skeleton"
import { Input } from "@/components/ui/input"
import { Panel, ScreenHeader } from "@/components/shell/Panel"
import { ExtensionChip } from "@/components/shell/ExtensionChip"
import { usePhp } from "@/store/php"
import { useUI } from "@/store/ui"

export function PhpScreen() {
  const versions = usePhp((s) => s.versions)
  const active = usePhp((s) => s.active)
  const loading = usePhp((s) => s.loading)
  const error = usePhp((s) => s.error)
  const hydrate = usePhp((s) => s.hydrate)
  const activate = usePhp((s) => s.use)
  const removeVersion = usePhp((s) => s.remove)
  const setFirstRunOpen = useUI((s) => s.setFirstRunOpen)
  const openModal = useUI((s) => s.openModal)

  const switchTo = (ver: string) => {
    void activate(ver).catch((e: unknown) => {
      toast.error(`Kaarrot couldn't switch to PHP ${ver}: ${String(e)}`)
    })
  }

  const confirmRemove = (ver: string) =>
    useUI.getState().openModal({
      kind: "confirm",
      text: `Remove PHP ${ver}? Its files are deleted from Kaarrot's data. You can install it again from Install components.`,
      confirmLabel: "Remove",
      onConfirm: () => {
        void removeVersion(ver).then(
          () => toast.success(`Removed PHP ${ver}`),
          (e: unknown) => toast.error(String(e)),
        )
      },
    })

  return (
    <div className="min-h-0 flex-1 overflow-y-auto px-[18px] py-3.5">
      <div className="mb-3">
        <ScreenHeader
          title="PHP"
          subtitle={active ? `active ${active}` : undefined}
        />
      </div>

      <div className="flex flex-col gap-3">
        <Panel>
          <div className="mb-2.5 text-[13px] font-bold">Versions</div>
          {loading ? (
            <div className="flex flex-col gap-1.5" aria-busy>
              <Skeleton className="h-9 rounded-lg" />
              <Skeleton className="h-9 rounded-lg" />
            </div>
          ) : error ? (
            <div className="rounded-lg border border-destructive/40 bg-destructive/10 px-3.5 py-3">
              <p className="text-[12.5px] font-semibold text-foreground">
                Kaarrot couldn't read the installed PHP versions.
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
          ) : versions.length === 0 ? (
            <div className="rounded-lg border border-dashed border-border px-3.5 py-3">
              <p className="text-[12.5px] font-semibold text-foreground/70">
                No PHP installed
              </p>
              <p className="mt-1.5 text-[11.5px] leading-relaxed text-muted-foreground">
                Sites need a PHP runtime before they can be served. Install one
                and it appears here.
              </p>
              <Button
                variant="secondary"
                size="sm"
                className="mt-2.5"
                onClick={() => setFirstRunOpen(true)}
              >
                Install PHP
              </Button>
            </div>
          ) : (
            <div className="flex flex-col gap-1.5">
              {versions.map((v) => (
                <div
                  key={v.ver}
                  className="flex flex-wrap items-center gap-2.5 rounded-lg border border-border bg-secondary px-2.5 py-2"
                >
                  <span className="font-mono text-[12.5px] font-bold">{v.ver}</span>
                  {v.state === "active" ? (
                    <Badge variant="default">active</Badge>
                  ) : (
                    <Badge variant="secondary">installed</Badge>
                  )}
                  <div className="flex-1" />
                  {v.state !== "active" ? (
                    <Button variant="default" size="sm" onClick={() => switchTo(v.ver)}>
                      Use
                    </Button>
                  ) : null}
                  <Button
                    variant="ghost"
                    size="sm"
                    className="text-destructive hover:text-destructive"
                    onClick={() => confirmRemove(v.ver)}
                  >
                    Remove
                  </Button>
                </div>
              ))}
            </div>
          )}
        </Panel>

        {versions.length > 0 ? (
          <ExtensionsPanel versions={versions.map((v) => v.ver)} active={active} />
        ) : null}

        <Panel>
          <div className="mb-2.5 text-[13px] font-bold">php.ini</div>
          <div className="flex flex-wrap items-center gap-3">
            <p className="min-w-0 flex-1 text-[12.5px] text-muted-foreground">
              Change memory limits, upload sizes, error reporting and other
              settings. Add only what you want to change — it applies to every
              PHP version, on your sites and on the command line.
            </p>
            <Button
              variant="outline"
              size="sm"
              onClick={() => openModal({ kind: "configEditor", service: "php" })}
            >
              Edit overrides
            </Button>
          </div>
        </Panel>
      </div>
    </div>
  )
}

function ExtensionsPanel({ versions, active }: { versions: string[]; active: string }) {
  const [picked, setPicked] = useState<string | null>(null)
  const [filter, setFilter] = useState("")
  const ver = picked !== null && versions.includes(picked) ? picked : active || versions[0] || ""
  const list = usePhp((s) => s.extensions[ver])
  const loading = usePhp((s) => s.extensionsLoading[ver] ?? false)
  const error = usePhp((s) => s.extensionsError[ver] ?? null)
  const pending = usePhp((s) => s.extensionPending)
  const load = usePhp((s) => s.loadExtensions)
  const setExtension = usePhp((s) => s.setExtension)

  useEffect(() => {
    if (ver && list === undefined && !loading && !error) void load(ver)
  }, [ver, list, loading, error, load])

  const toggle = (name: string, on: boolean) => {
    void setExtension(ver, name, on).then(
      () => {
        const row = usePhp.getState().extensions[ver]?.find((e) => e.name === name)
        if (on && row && !row.loaded) {
          toast.warning(`PHP ${ver} didn't load ${name} — see the PHP log on the Logs screen`)
        } else {
          toast.success(`${name} ${on ? "on" : "off"} for PHP ${ver}`)
        }
      },
      (e: unknown) => toast.error(`Couldn't switch ${name}: ${String(e)}`),
    )
  }

  const q = filter.trim().toLowerCase()
  const shown = (list ?? []).filter((e) => !q || e.name.includes(q))
  const onCount = (list ?? []).filter((e) => e.on).length

  return (
    <Panel>
      <div className="mb-2.5 flex flex-wrap items-center gap-2">
        <div className="text-[13px] font-bold">Extensions</div>
        {list ? (
          <span className="text-[11px] text-muted-foreground">
            {onCount} of {list.length} on
          </span>
        ) : null}
        <div className="flex-1" />
        <div className="flex gap-1" role="group" aria-label="PHP version">
          {versions.map((v) => (
            <Button
              key={v}
              size="sm"
              variant={v === ver ? "default" : "secondary"}
              className="font-mono"
              onClick={() => setPicked(v)}
            >
              {v}
            </Button>
          ))}
        </div>
      </div>

      {loading && !list ? (
        <div className="flex flex-col gap-1.5" aria-busy>
          <Skeleton className="h-8 rounded-lg" />
          <Skeleton className="h-8 rounded-lg" />
          <Skeleton className="h-8 rounded-lg" />
        </div>
      ) : error && !list ? (
        <div className="rounded-lg border border-destructive/40 bg-destructive/10 px-3.5 py-3">
          <p className="text-[12.5px] font-semibold text-foreground">
            Kaarrot couldn't read PHP {ver}'s extensions.
          </p>
          <p className="mt-1 text-[11.5px] text-muted-foreground">{error}</p>
          <Button variant="secondary" size="sm" className="mt-2.5" onClick={() => void load(ver)}>
            Try again
          </Button>
        </div>
      ) : list ? (
        <>
          <Input
            value={filter}
            onChange={(e) => setFilter(e.target.value)}
            placeholder="Filter extensions"
            aria-label="Filter extensions"
            className="mb-2 h-8"
          />
          {/* Each chip is the switch itself (see ExtensionChip): a click
              anywhere on it toggles, the store flips it at once and puts it
              back if the daemon refuses. */}
          <div className="grid grid-cols-[repeat(auto-fill,minmax(210px,1fr))] gap-1.5">
            {shown.map((e) => (
              <ExtensionChip
                key={e.name}
                ext={e}
                version={ver}
                busy={pending[`${ver}:${e.name}`] ?? false}
                onToggle={toggle}
              />
            ))}
          </div>
          {shown.length === 0 ? (
            <p className="text-[11.5px] text-muted-foreground">No extension matches.</p>
          ) : null}
          <p className="mt-2.5 text-[11px] leading-relaxed text-muted-foreground">
            Switching one rewrites PHP {ver}'s php.ini and restarts only that
            version's workers. Xdebug is switched on the Debug screen; mysqli is
            always on.
          </p>
        </>
      ) : null}
    </Panel>
  )
}
