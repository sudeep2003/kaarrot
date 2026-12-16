import { Globe, FolderOpen, Settings, Trash2, LogIn, Loader2 } from "lucide-react"
import { toast } from "sonner"

import { Button } from "@/components/ui/button"
import { Input } from "@/components/ui/input"
import { Badge } from "@/components/ui/badge"
import { Skeleton } from "@/components/ui/skeleton"
import { ScreenHeader } from "@/components/shell/Panel"
import { PhpVersionSelect } from "@/components/shell/PhpVersionSelect"
import { useProjects } from "@/store/projects"
import { useUI } from "@/store/ui"
import { deleteProject } from "@/lib/projectActions"
import { diagnostics } from "@/lib/ipc"
import type { Project } from "@/lib/types"

async function openPath(target: string) {
  try {
    await diagnostics.openPath(target)
  } catch (e) {
    toast.error(`Kaarrot couldn't open ${target}: ${String(e)}`)
  }
}

export function ProjectsScreen() {
  const projects = useProjects((s) => s.projects)
  const loading = useProjects((s) => s.loading)
  const loadError = useProjects((s) => s.error)
  const hydrate = useProjects((s) => s.hydrate)
  const query = useProjects((s) => s.query)
  const setQuery = useProjects((s) => s.setQuery)
  const setPhp = useProjects((s) => s.setPhp)
  const wpLoginCapable = useProjects((s) => s.wpLoginCapable)
  const wpLoginPending = useProjects((s) => s.wpLoginPending)
  const wordpressLogin = useProjects((s) => s.wordpressLogin)
  const openModal = useUI((s) => s.openModal)
  const openDrawer = useUI((s) => s.openDrawer)

  const q = query.trim().toLowerCase()
  const filtered = q
    ? projects.filter(
        (p) =>
          p.name.toLowerCase().includes(q) ||
          p.url.toLowerCase().includes(q) ||
          p.path.toLowerCase().includes(q),
      )
    : projects

  return (
    <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
      <div className="flex-none px-[18px] pt-3.5 pb-2.5">
        <ScreenHeader title="Projects">
          <Input
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder="Search projects…"
            className="w-52"
          />
          {/* No "Import…" button until an adopt-existing-folder flow exists:
              the one that was here opened this same New project form, which
              scaffolds a fresh project into a new folder — the opposite of
              what the label promised. */}
          <Button onClick={() => openModal({ kind: "newProject" })}>
            + New project
          </Button>
        </ScreenHeader>
      </div>

      <div className="flex min-h-0 flex-1 flex-col gap-2 overflow-y-auto px-[18px] pb-4">
        {/* A failed read is not an empty list: "No projects yet" here used to
            invite someone whose daemon was down to create a project that
            already exists. */}
        {loading && projects.length === 0 ? (
          <div className="flex flex-col gap-2" aria-busy>
            <Skeleton className="h-14 rounded-xl" />
            <Skeleton className="h-14 rounded-xl" />
          </div>
        ) : loadError ? (
          <div className="rounded-xl border border-destructive/40 bg-destructive/10 px-3.5 py-3">
            <p className="text-[12.5px] font-semibold text-foreground">
              Kaarrot couldn't read your projects.
            </p>
            <p className="mt-1 text-[11.5px] text-muted-foreground">{loadError}</p>
            <Button
              variant="secondary"
              size="sm"
              className="mt-2.5"
              onClick={() => void hydrate()}
            >
              Try again
            </Button>
          </div>
        ) : projects.length === 0 ? (
          <div className="mx-auto mt-10 max-w-sm rounded-xl border border-dashed border-border px-4 py-5 text-center">
            <p className="text-[13px] font-semibold text-foreground/70">
              No projects yet
            </p>
            <p className="mt-1.5 text-[11.5px] leading-relaxed text-muted-foreground">
              A project gets its own <span className="font-mono">.test</span>{" "}
              address, a virtual host and — if you want it — a certificate.
            </p>
            <Button className="mt-3" onClick={() => openModal({ kind: "newProject" })}>
              New project
            </Button>
          </div>
        ) : filtered.length === 0 ? (
          <div className="py-10 text-center text-[12.5px] text-muted-foreground">
            No projects match "{query}".
          </div>
        ) : (
          filtered.map((p) => (
            <ProjectRow
              key={p.id}
              project={p}
              canWpLogin={wpLoginCapable.includes(p.id)}
              wpLoginBusy={wpLoginPending === p.id}
              onWpLogin={() => {
                void (async () => {
                  const t = toast.loading(`Signing in to ${p.name}…`)
                  try {
                    await wordpressLogin(p.id)
                    toast.success("Opening wp-admin", { id: t })
                  } catch (e) {
                    toast.error(String(e), { id: t })
                  }
                })()
              }}
              onSetPhp={(ver) =>
                void setPhp(p.id, ver).catch((e: unknown) => {
                  toast.error(`Kaarrot couldn't switch ${p.name} to PHP ${ver}: ${String(e)}`)
                })
              }
              onSettings={() => openDrawer(p.id)}
              onDelete={() =>
                openModal({
                  kind: "confirm",
                  text: [
                    `Delete ${p.name}? This removes its vhost and hosts entry`,
                    p.db
                      ? ` and permanently deletes its database ${p.db}, with all its tables.`
                      : ".",
                    ` The files in ${p.path} are kept.`,
                  ].join(""),
                  confirmLabel: "Delete",
                  onConfirm: () => void deleteProject(p.id),
                })
              }
            />
          ))
        )}
      </div>
    </div>
  )
}

function ProjectRow({
  project,
  canWpLogin,
  wpLoginBusy,
  onWpLogin,
  onSetPhp,
  onSettings,
  onDelete,
}: {
  project: Project
  canWpLogin: boolean
  wpLoginBusy: boolean
  onWpLogin: () => void
  onSetPhp: (ver: string) => void
  onSettings: () => void
  onDelete: () => void
}) {
  const link = `${project.ssl ? "https://" : "http://"}${project.url}`

  return (
    <div className="flex items-center gap-3 rounded-xl border border-border bg-card p-3">
      <div className="grid size-9 shrink-0 place-items-center rounded-lg bg-primary/15 font-extrabold text-primary">
        {project.name[0].toUpperCase()}
      </div>

      <div className="w-48 shrink-0">
        <div className="truncate text-[13px] font-bold">{project.name}</div>
        <div className="truncate font-mono text-[11px] text-primary">{link}</div>
      </div>

      <div className="min-w-0 flex-1 truncate font-mono text-[11px] text-muted-foreground">
        {project.path}
      </div>

      {project.ssl ? (
        <Badge variant="outline" className="text-success">
          SSL
        </Badge>
      ) : (
        <Badge variant="secondary" className="text-muted-foreground">
          no SSL
        </Badge>
      )}

      <PhpVersionSelect
        value={project.phpVer}
        onChange={onSetPhp}
        size="sm"
        label={`PHP version for ${project.name}`}
      />

      <div className="flex items-center gap-1">
        {/* WordPress only, and only when the daemon can actually complete the
            login — never render a button that would do nothing. */}
        {canWpLogin && (
          <Button
            variant="ghost"
            size="icon-sm"
            title="Log in to WP Admin"
            aria-label={`Log in to WP Admin for ${project.name}`}
            aria-busy={wpLoginBusy}
            disabled={wpLoginBusy}
            className="text-primary hover:bg-primary/10 hover:text-primary"
            onClick={onWpLogin}
          >
            {wpLoginBusy ? <Loader2 className="animate-spin" /> : <LogIn />}
          </Button>
        )}
        {/* Only actions Kaarrot can actually carry out live here. Public
            tunnels, an editor launcher and a terminal have nothing behind
            them, so they are absent rather than present and inert. */}
        <Button
          variant="ghost"
          size="icon-sm"
          title="Open in browser"
          aria-label={`Open ${project.url} in the browser`}
          onClick={() => void openPath(link)}
        >
          <Globe />
        </Button>
        <Button
          variant="ghost"
          size="icon-sm"
          title="Show project folder"
          aria-label={`Show the folder for ${project.name}`}
          onClick={() => void openPath(project.path)}
        >
          <FolderOpen />
        </Button>
        <Button
          variant="ghost"
          size="icon-sm"
          title="Settings"
          onClick={onSettings}
        >
          <Settings />
        </Button>
        <Button
          variant="ghost"
          size="icon-sm"
          title="Delete"
          className="hover:bg-destructive/10 hover:text-destructive"
          onClick={onDelete}
        >
          <Trash2 />
        </Button>
      </div>
    </div>
  )
}
