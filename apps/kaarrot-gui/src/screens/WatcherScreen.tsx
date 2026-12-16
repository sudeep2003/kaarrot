import { Eye } from "lucide-react"
import { toast } from "sonner"
import { Button } from "@/components/ui/button"
import { Input } from "@/components/ui/input"
import { Switch } from "@/components/ui/switch"
import { Panel, ScreenHeader, Unavailable } from "@/components/shell/Panel"
import { useWatcher } from "@/store/watcher"
import { pickFolder } from "@/lib/folders"

export function WatcherScreen() {
  const enabled = useWatcher((s) => s.enabled)
  const dir = useWatcher((s) => s.dir)
  const autoSsl = useWatcher((s) => s.autoSsl)
  const error = useWatcher((s) => s.error)
  const toggle = useWatcher((s) => s.toggle)
  const setDir = useWatcher((s) => s.setDir)
  const commitDir = useWatcher((s) => s.commitDir)
  const toggleAutoSsl = useWatcher((s) => s.toggleAutoSsl)

  const browse = async () => {
    try {
      const picked = await pickFolder("Folder to watch for new projects", dir || undefined)
      if (!picked) return
      setDir(picked)
      await commitDir()
    } catch (e) {
      toast.error(`Kaarrot couldn't open the folder picker: ${String(e)}`)
    }
  }

  return (
    <div className="min-h-0 flex-1 overflow-y-auto px-[18px] py-3.5">
      <div className="mb-3">
        <ScreenHeader
          title="Watcher"
          subtitle={
            enabled ? "watching for new project folders" : "not watching"
          }
        >
          <span className="text-[11.5px] font-semibold text-muted-foreground">
            {enabled ? "on" : "off"}
          </span>
          <Switch
            checked={enabled}
            onCheckedChange={() => void toggle()}
            aria-label="Watch for new project folders"
          />
        </ScreenHeader>
      </div>

      <div className="flex flex-col gap-3">
        {error ? (
          <div className="rounded-xl border border-destructive/40 bg-destructive/10 px-3.5 py-3">
            <p className="text-[12.5px] font-semibold text-foreground">
              Kaarrot couldn't save the watcher settings.
            </p>
            <p className="mt-1 text-[11.5px] text-muted-foreground">{error}</p>
          </div>
        ) : null}

        <Panel className="flex flex-wrap items-center gap-3">
          <label
            htmlFor="watched-folder"
            className="flex shrink-0 items-center gap-2 text-[12px] font-semibold"
          >
            <Eye className="size-4 text-muted-foreground" />
            Watched folder
          </label>
          <Input
            id="watched-folder"
            value={dir}
            onChange={(e) => setDir(e.target.value)}
            onBlur={() => void commitDir()}
            placeholder="Choose a folder to watch"
            className="min-w-[220px] flex-1 font-mono"
          />
          <Button variant="secondary" onClick={() => void browse()}>
            Browse…
          </Button>
        </Panel>

        <Panel className="flex flex-col gap-3">
          <div className="flex items-center gap-4">
            <div className="min-w-0 flex-1">
              <div className="text-[12px] font-semibold">Auto-SSL</div>
              <div className="text-[11px] text-muted-foreground">
                Issue a certificate for each project the watcher creates
              </div>
            </div>
            <Switch
              checked={autoSsl}
              onCheckedChange={() => void toggleAutoSsl()}
              aria-label="Issue a certificate for each project the watcher creates"
            />
          </div>
        </Panel>

        <Panel>
          <div className="mb-2.5 text-[13px] font-bold">Activity</div>
          <Unavailable title="The watcher doesn't keep an activity log yet">
            Projects it creates appear on the Projects screen as soon as they're
            provisioned.
          </Unavailable>
        </Panel>
      </div>
    </div>
  )
}
