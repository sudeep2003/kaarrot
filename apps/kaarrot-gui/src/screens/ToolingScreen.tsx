import { useState } from "react"
import { toast } from "sonner"
import { Copy, ExternalLink, Globe, Wrench } from "lucide-react"
import { Button } from "@/components/ui/button"
import { Skeleton } from "@/components/ui/skeleton"
import { Input } from "@/components/ui/input"
import { Spinner } from "@/components/ui/spinner"
import { Panel, ScreenHeader, Unavailable } from "@/components/shell/Panel"
import { useTooling } from "@/store/tooling"
import { useUI } from "@/store/ui"
import { useProjects } from "@/store/projects"
import { database, type TunnelProvider } from "@/lib/ipc"

export function ToolingScreen() {
  const binaries = useTooling((s) => s.binaries)
  const loading = useTooling((s) => s.loading)
  const error = useTooling((s) => s.error)
  const hydrate = useTooling((s) => s.hydrate)
  const setFirstRunOpen = useUI((s) => s.setFirstRunOpen)

  return (
    <div className="min-h-0 flex-1 overflow-y-auto px-[18px] py-3.5">
      <div className="mb-3">
        <ScreenHeader title="Tooling" />
      </div>

      <div className="flex flex-wrap items-start gap-3">
        <Panel className="min-w-0 flex-[1.4_1_340px]">
          <div className="mb-2.5 text-[13px] font-bold">Commands</div>
          <Unavailable title="Running project commands from Kaarrot isn't available yet">
            Composer, Artisan, npm and Git still work from your own terminal —
            Kaarrot doesn't put a version of them on screen it hasn't checked.
          </Unavailable>
        </Panel>

        <div className="flex min-w-0 flex-[1_1_260px] flex-col gap-3">
          <TunnelsPanel />

          <Panel>
            <div className="mb-2.5 flex items-center gap-2 text-[13px] font-bold">
              <Wrench className="size-3.5 text-muted-foreground" />
              Installed binaries
            </div>
            {loading ? (
              <div className="flex flex-col gap-1.5" aria-busy>
                <Skeleton className="h-8 rounded-lg" />
                <Skeleton className="h-8 rounded-lg" />
                <Skeleton className="h-8 rounded-lg" />
              </div>
            ) : error ? (
              <div className="rounded-lg border border-destructive/40 bg-destructive/10 px-3 py-2.5">
                <p className="text-[12px] font-semibold text-foreground">
                  Kaarrot couldn't read the installed binaries.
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
            ) : binaries.length === 0 ? (
              <div className="rounded-lg border border-dashed border-border px-3.5 py-3">
                <p className="text-[12.5px] font-semibold text-foreground/70">
                  Nothing installed yet
                </p>
                <p className="mt-1.5 text-[11.5px] leading-relaxed text-muted-foreground">
                  Install PHP, a web server and a database to start serving sites.
                </p>
                <Button
                  variant="secondary"
                  size="sm"
                  className="mt-2.5"
                  onClick={() => setFirstRunOpen(true)}
                >
                  Install components
                </Button>
              </div>
            ) : (
              <div className="flex flex-col gap-1.5">
                {binaries.map((b) => (
                  <div
                    key={b.name}
                    className="flex items-center gap-2.5 rounded-lg border border-border bg-secondary px-2.5 py-1.5"
                  >
                    <span className="size-[7px] shrink-0 rounded-full bg-success" />
                    <span className="font-mono text-[12px] font-bold whitespace-nowrap">
                      {b.name}
                    </span>
                    <span className="min-w-0 flex-1 truncate font-mono text-[10.5px] text-muted-foreground">
                      {b.meta}
                    </span>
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

function TunnelsPanel() {
  const projects = useProjects((s) => s.projects)
  const tunnels = useTooling((s) => s.tunnels)
  const pending = useTooling((s) => s.tunnelPending)
  const errors = useTooling((s) => s.tunnelError)
  const cloudflaredInstalled = useTooling((s) => s.cloudflaredInstalled)
  const tunnelsError = useTooling((s) => s.tunnelsError)
  const refreshTunnels = useTooling((s) => s.refreshTunnels)
  const ngrokTokenSaved = useTooling((s) => s.ngrokTokenSaved)
  const start = useTooling((s) => s.startTunnel)
  const stop = useTooling((s) => s.stopTunnel)
  const saveToken = useTooling((s) => s.saveNgrokToken)
  const [provider, setProvider] = useState<TunnelProvider>("cloudflare")
  const [token, setToken] = useState("")
  const [savingToken, setSavingToken] = useState(false)

  const onStart = (id: string, name: string) => {
    void start(id, provider).then(
      (t) => toast.success(`${name} is public at ${t.url ?? "its tunnel"}`),
      (e: unknown) => toast.error(`Couldn't share ${name}: ${String(e)}`),
    )
  }
  const onStop = (id: string, name: string) => {
    void stop(id).catch((e: unknown) => toast.error(`Couldn't stop ${name}'s tunnel: ${String(e)}`))
  }
  const copy = async (url: string) => {
    try {
      await navigator.clipboard.writeText(url)
      toast.success("Public URL copied")
    } catch (e) {
      toast.error(`Kaarrot couldn't reach the clipboard: ${String(e)}`)
    }
  }
  const onSaveToken = async () => {
    setSavingToken(true)
    try {
      await saveToken(token)
      setToken("")
      toast.success("ngrok authtoken saved")
    } catch (e) {
      toast.error(String(e))
    } finally {
      setSavingToken(false)
    }
  }

  const needsToken = provider === "ngrok" && !ngrokTokenSaved

  return (
    <Panel>
      <div className="mb-2 flex items-center gap-2">
        <Globe className="size-3.5 text-muted-foreground" />
        <div className="text-[13px] font-bold">Public sharing</div>
        <div className="flex-1" />
        <div className="flex gap-1" role="group" aria-label="Tunnel provider">
          {(["cloudflare", "ngrok"] as const).map((p) => (
            <Button
              key={p}
              size="sm"
              variant={p === provider ? "default" : "secondary"}
              onClick={() => setProvider(p)}
            >
              {p === "cloudflare" ? "Cloudflare" : "ngrok"}
            </Button>
          ))}
        </div>
      </div>
      <p className="mb-2.5 text-[11.5px] leading-relaxed text-muted-foreground">
        {provider === "cloudflare"
          ? "A quick tunnel: no account, a new random trycloudflare.com address each time."
          : "Uses your ngrok account, so its plan's limits and domains apply."}{" "}
        Anyone with the URL can reach the site while the tunnel runs.
        {provider === "cloudflare" && !cloudflaredInstalled
          ? " The first start downloads cloudflared."
          : ""}
      </p>

      {provider === "ngrok" ? (
        <div className="mb-2.5 flex items-center gap-2">
          <Input
            type="password"
            value={token}
            onChange={(e) => setToken(e.target.value)}
            placeholder={ngrokTokenSaved ? "Authtoken saved — paste a new one to replace it" : "ngrok authtoken"}
            aria-label="ngrok authtoken"
            className="h-8"
          />
          <Button
            size="sm"
            variant="secondary"
            disabled={savingToken || token.trim() === ""}
            onClick={() => void onSaveToken()}
          >
            Save
          </Button>
        </div>
      ) : null}

      {tunnelsError ? (
        <div className="mb-2.5 rounded-lg border border-destructive/40 bg-destructive/10 px-3 py-2.5">
          <p className="text-[12px] font-semibold text-foreground">
            Kaarrot couldn't read the running tunnels.
          </p>
          <p className="mt-1 text-[11.5px] text-muted-foreground">{tunnelsError}</p>
          <Button variant="secondary" size="sm" className="mt-2" onClick={() => void refreshTunnels()}>
            Try again
          </Button>
        </div>
      ) : null}
      {projects.length === 0 ? (
        <p className="text-[11.5px] text-muted-foreground">Create a project to share it.</p>
      ) : (
        <div className="flex flex-col gap-1.5">
          {projects.map((p) => {
            const t = tunnels[p.id]
            const busy = pending[p.id]
            const err = errors[p.id]
            return (
              <div key={p.id} className="rounded-lg border border-border bg-secondary px-2.5 py-2">
                <div className="flex items-center gap-2">
                  <span className="min-w-0 flex-1 truncate text-[12.5px] font-semibold">{p.name}</span>
                  {busy ? <Spinner className="size-3.5" /> : null}
                  {t ? (
                    <Button
                      size="sm"
                      variant="secondary"
                      disabled={busy !== undefined}
                      onClick={() => onStop(p.id, p.name)}
                    >
                      Stop
                    </Button>
                  ) : (
                    <Button
                      size="sm"
                      disabled={busy !== undefined || needsToken}
                      title={needsToken ? "Save your ngrok authtoken first" : undefined}
                      onClick={() => onStart(p.id, p.name)}
                    >
                      {busy === "starting" ? "Starting…" : "Share"}
                    </Button>
                  )}
                </div>
                {t?.url ? (
                  <div className="mt-1.5 flex items-center gap-1.5">
                    <span className="min-w-0 flex-1 truncate font-mono text-[11.5px] text-primary" title={t.url}>
                      {t.url}
                    </span>
                    <Button size="icon-sm" variant="ghost" aria-label="Copy the public URL" onClick={() => void copy(t.url ?? "")}>
                      <Copy className="size-3.5" />
                    </Button>
                    <Button
                      size="icon-sm"
                      variant="ghost"
                      aria-label="Open the public URL"
                      onClick={() => void database.openUrl(t.url ?? "")}
                    >
                      <ExternalLink className="size-3.5" />
                    </Button>
                  </div>
                ) : t ? (
                  <p className="mt-1 text-[11px] text-muted-foreground">Connecting…</p>
                ) : null}
                {err && !t ? <p className="mt-1 text-[11px] text-destructive">{err}</p> : null}
              </div>
            )
          })}
        </div>
      )}
    </Panel>
  )
}
