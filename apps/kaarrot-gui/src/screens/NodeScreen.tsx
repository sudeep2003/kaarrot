import { toast } from "sonner"
import { Button } from "@/components/ui/button"
import { Badge } from "@/components/ui/badge"
import { Skeleton } from "@/components/ui/skeleton"
import { Panel, ScreenHeader } from "@/components/shell/Panel"
import { useNode } from "@/store/node"
import { useUI } from "@/store/ui"
import { useProjects } from "@/store/projects"

export function NodeScreen() {
  const versions = useNode((s) => s.versions)
  const active = useNode((s) => s.active)
  const loading = useNode((s) => s.loading)
  const error = useNode((s) => s.error)
  const hydrate = useNode((s) => s.hydrate)
  const activate = useNode((s) => s.use)
  const removeVersion = useNode((s) => s.remove)
  const setFirstRunOpen = useUI((s) => s.setFirstRunOpen)
  const openDrawer = useUI((s) => s.openDrawer)
  const projects = useProjects((s) => s.projects)
  const pinned = projects.filter((p) => p.node !== undefined)

  const switchTo = (ver: string) => {
    void activate(ver).catch((e: unknown) => {
      toast.error(`Kaarrot couldn't switch to Node ${ver}: ${String(e)}`)
    })
  }

  const confirmRemove = (ver: string) =>
    useUI.getState().openModal({
      kind: "confirm",
      text: `Remove Node ${ver}? Its files are deleted from Kaarrot's data. You can install it again from Install components.`,
      confirmLabel: "Remove",
      onConfirm: () => {
        void removeVersion(ver).then(
          () => toast.success(`Removed Node ${ver}`),
          (e: unknown) => toast.error(String(e)),
        )
      },
    })

  return (
    <div className="min-h-0 flex-1 overflow-y-auto px-[18px] py-3.5">
      <div className="mb-3">
        <ScreenHeader
          title="Node.js"
          subtitle={active ? `active ${active} · global` : undefined}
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
                Kaarrot couldn't read the installed Node versions.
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
                No Node.js installed
              </p>
              <p className="mt-1.5 text-[11.5px] leading-relaxed text-muted-foreground">
                Install a runtime to build front-end assets alongside your PHP
                sites.
              </p>
              <Button
                variant="secondary"
                size="sm"
                className="mt-2.5"
                onClick={() => setFirstRunOpen(true)}
              >
                Install Node.js
              </Button>
            </div>
          ) : (
            <div className="flex flex-col gap-1.5">
              {versions.map((v) => (
                <div
                  key={v.ver}
                  className="flex items-center gap-2.5 rounded-lg border border-border bg-secondary px-2.5 py-2"
                >
                  <span className="whitespace-nowrap font-mono text-[12.5px] font-bold">
                    {v.ver}
                  </span>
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

        <Panel>
          <div className="mb-1.5 text-[13px] font-bold">How switching works</div>
          <div className="flex flex-col gap-2 text-[11.5px] leading-[1.8] text-muted-foreground">
            {/* Said as it is: the choice is stored and used whenever Kaarrot
                runs node, npm or npx (`kaarrot run`).
                Nothing changes the user's PATH, so their own terminal keeps
                its own node — this used to claim a PATH shim nothing installs. */}
            <p>
              The version you pick here is the global default: Kaarrot uses it
              whenever it runs node, npm, npx, yarn, pnpm or bun for a project
              that isn't pinned, with <code>kaarrot run</code> in a terminal.
            </p>
            <p>
              A project can be pinned to its own version in its settings, or
              from its <code>.nvmrc</code> / <code>.node-version</code> — read
              when the project is created, or again with "From .nvmrc". Its
              commands then run under that version instead.
            </p>
            <p>
              Your own terminal is left alone: typing node or npm there still
              runs whichever Node.js your PATH finds first.
            </p>
          </div>
        </Panel>

        <Panel>
          <div className="mb-2.5 text-[13px] font-bold">Per-project versions</div>
          {pinned.length === 0 ? (
            <p className="text-[11.5px] leading-relaxed text-muted-foreground">
              No project is pinned — every project uses the global version
              {active ? ` (${active})` : ""}.
            </p>
          ) : (
            <div className="flex flex-col gap-1.5">
              {pinned.map((p) => (
                <div
                  key={p.id}
                  className="flex items-center gap-2.5 rounded-lg border border-border bg-secondary px-2.5 py-2"
                >
                  <span className="min-w-0 flex-1 truncate text-[12.5px] font-semibold">
                    {p.name}
                  </span>
                  <Badge variant="secondary" className="font-mono">
                    node {p.node}
                  </Badge>
                  <Button variant="ghost" size="sm" onClick={() => openDrawer(p.id)}>
                    Settings
                  </Button>
                </div>
              ))}
            </div>
          )}
        </Panel>
      </div>
    </div>
  )
}
