import { Database, ExternalLink } from "lucide-react"
import { toast } from "sonner"

import { Button } from "@/components/ui/button"
import { Input } from "@/components/ui/input"
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select"
import { Skeleton } from "@/components/ui/skeleton"
import { Panel, ScreenHeader, Unavailable } from "@/components/shell/Panel"
import { DB_ENGINES, engineInfo, enginePort, MAX_BACKUP_KEEP, useDatabase } from "@/store/database"
import { useServices } from "@/store/services"
import { useUI } from "@/store/ui"
import { cn } from "@/lib/utils"
import type { DbEngine } from "@/lib/types"

function reason(e: unknown): string {
  return e instanceof Error ? e.message : String(e)
}

export function DatabaseScreen() {
  const engine = useDatabase((s) => s.engine)
  const setEngine = useDatabase((s) => s.setEngine)
  const info = engineInfo(engine)
  const port = useServices((s) => enginePort(engine, s.services))
  const databases = useDatabase((s) => s.databases)
  const clients = useDatabase((s) => s.clients)
  const loading = useDatabase((s) => s.loading)
  const error = useDatabase((s) => s.error)
  const hydrate = useDatabase((s) => s.hydrate)
  const newName = useDatabase((s) => s.newName)
  const setNewName = useDatabase((s) => s.setNewName)
  const create = useDatabase((s) => s.create)
  const drop = useDatabase((s) => s.drop)
  const backupFolder = useDatabase((s) => s.backupFolder)
  const backupKeep = useDatabase((s) => s.backupKeep)
  const backupBusy = useDatabase((s) => s.backupBusy)
  const setBackupFolder = useDatabase((s) => s.setBackupFolder)
  const setBackupKeep = useDatabase((s) => s.setBackupKeep)
  const commitBackupSettings = useDatabase((s) => s.commitBackupSettings)
  const saveBackupSettings = () => {
    commitBackupSettings().catch((e: unknown) => {
      toast.error(
        `Couldn't save the backup settings: ${String(e)} — they will reset when Kaarrot restarts.`,
      )
    })
  }
  const launchClient = useDatabase((s) => s.launchClient)
  const installClient = useDatabase((s) => s.installClient)
  const openPhpMyAdmin = useDatabase((s) => s.openPhpMyAdmin)
  const runBackup = useDatabase((s) => s.runBackup)

  const launch = (id: string, label: string) => {
    void (async () => {
      const t = toast.loading(`Opening ${label} on ${info.label}…`)
      try {
        await launchClient(id)
        toast.success(`${label} opened, connected to ${info.label}`, { id: t })
      } catch (e) {
        toast.error(`Kaarrot couldn't open ${label}: ${reason(e)}`, { id: t })
      }
    })()
  }

  const install = (id: string, label: string) => {
    void (async () => {
      try {
        await installClient(id)
      } catch (e) {
        toast.error(`Kaarrot couldn't open the ${label} download page: ${reason(e)}`)
      }
    })()
  }

  const createDb = () => {
    void create().catch((e: unknown) => {
      toast.error(`Kaarrot couldn't create the database: ${reason(e)}`)
    })
  }

  const dropDb = (name: string) => {
    void drop(name).catch((e: unknown) => {
      toast.error(`Kaarrot couldn't drop ${name}: ${reason(e)}`)
    })
  }

  const pickEngine = (next: DbEngine) => {
    void setEngine(next).catch((e: unknown) => {
      toast.error(`Kaarrot couldn't read ${engineInfo(next).label}'s databases: ${reason(e)}`)
    })
  }

  const openAdmin = () => {
    void (async () => {
      const t = toast.loading("Opening phpMyAdmin…")
      try {
        await openPhpMyAdmin()
        toast.success("phpMyAdmin opened in your browser", { id: t })
      } catch (e) {
        toast.error(reason(e), { id: t })
      }
    })()
  }

  return (
    <div className="min-h-0 flex-1 overflow-y-auto px-[18px] py-3.5">
      <div className="mb-3">
        <ScreenHeader
          title="Database"
          subtitle={
            loading || error
              ? undefined
              : `${databases.length} ${databases.length === 1 ? "database" : "databases"}`
          }
        >
          {/* One server at a time: MySQL, MariaDB and PostgreSQL run side by
              side, and every panel below acts on the one picked here. */}
          <Select value={engine} onValueChange={(v) => pickEngine(v as DbEngine)}>
            <SelectTrigger
              size="sm"
              className="h-8 min-w-[124px] gap-1.5 text-[12px] font-semibold"
              aria-label="Choose which database server to manage"
            >
              <SelectValue>{(value) => engineInfo(value as DbEngine).label}</SelectValue>
            </SelectTrigger>
            <SelectContent>
              {DB_ENGINES.map((e) => (
                <SelectItem key={e.id} value={e.id}>
                  {e.label}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
          {/* phpMyAdmin speaks the MySQL protocol only; PostgreSQL is reached
              through the external clients below. */}
          {info.phpMyAdmin && (
            <Button variant="default" onClick={openAdmin}>
              Open phpMyAdmin
              <ExternalLink />
            </Button>
          )}
        </ScreenHeader>
      </div>

      <div className="flex flex-col gap-3">
        {/* Databases */}
        <Panel>
          <div className="mb-2.5 flex items-center gap-2">
            <div className="text-[13px] font-bold">Databases</div>
            <div className="flex-1" />
            <Input
              value={newName}
              onChange={(e) => setNewName(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter") createDb()
              }}
              placeholder="new_database"
              aria-label="Name for a new database"
              className="h-7 w-40 font-mono text-[11.5px]"
            />
            <Button variant="secondary" size="sm" onClick={createDb}>
              Create
            </Button>
          </div>

          {loading ? (
            <div className="flex flex-col gap-1.5" aria-busy>
              <Skeleton className="h-9 rounded-lg" />
              <Skeleton className="h-9 rounded-lg" />
            </div>
          ) : error ? (
            <div className="rounded-lg border border-destructive/40 bg-destructive/10 px-3.5 py-3">
              <p className="text-[12.5px] font-semibold text-foreground">
                Kaarrot couldn't reach {info.label}.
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
          ) : databases.length === 0 ? (
            <div className="rounded-lg border border-dashed border-border px-3.5 py-3">
              <p className="text-[12.5px] font-semibold text-foreground/70">
                No databases yet
              </p>
              <p className="mt-1.5 text-[11.5px] leading-relaxed text-muted-foreground">
                Name one above and create it — new projects can then be pointed
                at it.
              </p>
            </div>
          ) : (
            <div className="flex flex-col gap-1.5">
              {databases.map((db) => (
                <div
                  key={db.name}
                  className="flex items-center gap-2.5 rounded-lg border border-border bg-secondary px-2.5 py-2"
                >
                  <Database className="size-3.5 shrink-0 text-primary" />
                  <span className="font-mono text-[12.5px] font-bold">{db.name}</span>
                  <div className="flex-1" />
                  <Button
                    variant="destructive"
                    size="sm"
                    onClick={() =>
                      useUI.getState().openModal({
                        kind: "confirm",
                        text: `Drop database ${db.name}? This permanently deletes its tables.`,
                        confirmLabel: "Drop",
                        onConfirm: () => dropDb(db.name),
                      })
                    }
                  >
                    Drop
                  </Button>
                </div>
              ))}
            </div>
          )}
        </Panel>

        {/* External clients */}
        <Panel>
          <div className="text-[13px] font-bold">External clients</div>
          <div className="mb-2.5 text-[11px] text-muted-foreground">
            Desktop database clients Kaarrot found on this machine. Open starts one
            already connected to{" "}
            {`${info.label} (${engine === "postgres" ? "postgres" : "root"}@127.0.0.1:${port}).`}
          </div>
          {loading ? (
            <div className="flex flex-col gap-1.5" aria-busy>
              <Skeleton className="h-10 rounded-lg" />
              <Skeleton className="h-10 rounded-lg" />
            </div>
          ) : clients.length === 0 ? (
            <div className="rounded-lg border border-dashed border-border px-3.5 py-3">
              <p className="text-[12.5px] font-semibold text-foreground/70">
                No clients detected
              </p>
              <p className="mt-1.5 text-[11.5px] leading-relaxed text-muted-foreground">
                {info.phpMyAdmin
                  ? "phpMyAdmin is bundled and works in the browser — open it from the button above."
                  : `phpMyAdmin can't open ${info.label}. Install one of the desktop clients to browse its tables.`}
              </p>
            </div>
          ) : (
            <div className="flex flex-col gap-1.5">
              {clients.map((c) => {
                const detected = c.state === "detected"
                return (
                  <div
                    key={c.id}
                    className="flex items-center gap-2.5 rounded-lg border border-border bg-secondary px-2.5 py-2"
                  >
                    <span
                      className={cn(
                        "size-2 shrink-0 rounded-full",
                        detected ? "bg-success" : "bg-border",
                      )}
                    />
                    <div className="min-w-0 flex-1">
                      <div className="text-[12.5px] font-semibold">{c.name}</div>
                      <div className="text-[10.5px] text-muted-foreground">
                        {detected ? "installed" : "not installed"}
                      </div>
                    </div>
                    <Button
                      variant="secondary"
                      size="sm"
                      onClick={() =>
                        detected ? launch(c.id, c.name) : install(c.id, c.name)
                      }
                    >
                      {detected ? `Open ${info.label}` : "Get it"}
                    </Button>
                  </div>
                )
              })}
            </div>
          )}
        </Panel>

        {/* Backups */}
        <Panel>
          <div className="text-[13px] font-bold">Backups</div>
          <div className="mb-2.5 text-[11px] text-muted-foreground">
            A gzipped {info.dumpTool} of every {info.label} database.
          </div>
          <div className="grid grid-cols-[88px_1fr] items-center gap-2 text-[12px]">
            <label htmlFor="backup-folder" className="text-muted-foreground">
              Folder
            </label>
            <Input
              id="backup-folder"
              value={backupFolder}
              onChange={(e) => setBackupFolder(e.target.value)}
              onBlur={saveBackupSettings}
              placeholder="Kaarrot's own backups folder"
              className="font-mono text-[12px]"
            />
            <label htmlFor="backup-keep" className="text-muted-foreground">
              Keep
            </label>
            <Input
              id="backup-keep"
              type="number"
              min={1}
              max={MAX_BACKUP_KEEP}
              value={backupKeep}
              onChange={(e) =>
                setBackupKeep(Math.min(MAX_BACKUP_KEEP, Math.max(1, Number(e.target.value) || 1)))
              }
              onBlur={saveBackupSettings}
              className="font-mono text-[12px]"
            />
          </div>
          <div className="mt-3 flex flex-wrap items-center gap-2.5">
            <p className="min-w-[200px] flex-1 text-[10.5px] text-muted-foreground">
              Older archives beyond the last {backupKeep} are removed.
            </p>
            <Button
              variant="secondary"
              size="sm"
              disabled={backupBusy}
              onClick={() => {
                void (async () => {
                  const t = toast.loading(`Backing up ${info.label} databases…`)
                  try {
                    const path = await runBackup()
                    toast.success(`Backed up to ${path}`, { id: t })
                  } catch (e) {
                    toast.error(`Backup failed: ${String(e)}`, { id: t })
                  }
                })()
              }}
            >
              {backupBusy ? "Backing up…" : "Back up now"}
            </Button>
          </div>
          <Unavailable
            title="Scheduled backups aren't available yet"
            className="mt-3"
          >
            Kaarrot only backs up when you ask it to. Nothing runs on a timer.
          </Unavailable>
        </Panel>

        {/* Server settings + credentials */}
        <Panel>
          <div className="mb-2.5 text-[13px] font-bold">Server and credentials</div>
          <div className="flex flex-col gap-2">
            <div className="rounded-lg border border-border bg-secondary px-3 py-2 font-mono text-[11.5px]">
              {engine === "postgres"
                ? `postgres@127.0.0.1:${port}, no password`
                : `root@127.0.0.1:${port}, no password`}
            </div>
            <Unavailable
              title={`Changing the ${info.label} host, port or password isn't available yet`}
            >
              Kaarrot manages {info.label} on the loopback address with its own
              settings. A project uses it by naming it in its own .env
              (DB_CONNECTION={info.driver}).
            </Unavailable>
            <Unavailable title="Per-project database credentials aren't available yet">
              Kaarrot writes a project's database details when it creates the
              project. Editing them afterwards means editing that project's own
              config file.
            </Unavailable>
          </div>
        </Panel>
      </div>
    </div>
  )
}
