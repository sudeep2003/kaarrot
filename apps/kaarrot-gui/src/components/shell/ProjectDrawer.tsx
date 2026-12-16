import { useEffect, useState } from "react"
import { toast } from "sonner"
import {
  Sheet,
  SheetContent,
  SheetHeader,
  SheetTitle,
  SheetDescription,
  SheetFooter,
} from "@/components/ui/sheet"
import { Button } from "@/components/ui/button"
import { Input } from "@/components/ui/input"
import { Switch } from "@/components/ui/switch"
import { Label } from "@/components/ui/label"
import { PhpVersionSelect } from "@/components/shell/PhpVersionSelect"
import { NodeVersionSelect } from "@/components/shell/NodeVersionSelect"
import { SiteDomains } from "@/components/shell/SiteDomains"
import { ProjectWorkers } from "@/components/shell/ProjectWorkers"
import { isWildcard } from "@/lib/domains"
import { useUI } from "@/store/ui"
import { useProjects } from "@/store/projects"
import { engineInfo } from "@/store/database"
import { projects as projectsApi } from "@/lib/ipc"
import { cn } from "@/lib/utils"
import type { Project } from "@/lib/types"

function Section({ title, children }: { title: string; children: React.ReactNode }) {
  return (
    <div className="flex flex-col gap-2">
      <div className="text-[10px] font-semibold uppercase tracking-wider text-muted-foreground">
        {title}
      </div>
      {children}
    </div>
  )
}

function Row({ label, children }: { label: string; children: React.ReactNode }) {
  return (
    <div className="grid grid-cols-[92px_1fr] items-center gap-2">
      <Label className="text-[12px]">{label}</Label>
      {children}
    </div>
  )
}

function Fact({ value, mono = true }: { value: string; mono?: boolean }) {
  return (
    <span
      title={value}
      className={cn("truncate text-[12px] text-foreground", mono && "font-mono")}
    >
      {value}
    </span>
  )
}

export function ProjectDrawer() {
  const id = useUI((s) => s.drawerProjectId)
  const closeDrawer = useUI((s) => s.closeDrawer)
  const project = useProjects((s) => s.projects.find((p) => p.id === id))
  const update = useProjects((s) => s.update)
  const [draft, setDraft] = useState<Project | undefined>(project)
  const [saving, setSaving] = useState(false)
  const [saveError, setSaveError] = useState<string | null>(null)
  const [detecting, setDetecting] = useState(false)
  const [phpWarning, setPhpWarning] = useState<string | null>(null)
  const draftId = draft?.id
  const draftPhp = draft?.phpVer
  const savedPhp = project?.phpVer
  useEffect(() => {
    if (!draftId || !draftPhp || draftPhp === savedPhp) {
      setPhpWarning(null)
      return
    }
    let stale = false
    projectsApi.checkPhp(draftId, draftPhp).then(
      (r) => {
        if (!stale) setPhpWarning(r.warning)
      },
      () => {
        if (!stale) setPhpWarning(null)
      },
    )
    return () => {
      stale = true
    }
  }, [draftId, draftPhp, savedPhp])

  const [draftFor, setDraftFor] = useState(id)
  if (id !== draftFor || (draft === undefined && project !== undefined)) {
    setDraftFor(id)
    setDraft(project)
    setSaveError(null)
  }

  const set = <K extends keyof Project>(k: K, v: Project[K]) =>
    setDraft((d) => (d ? { ...d, [k]: v } : d))

  const detectNode = async () => {
    if (!draft) return
    setDetecting(true)
    try {
      const found = await projectsApi.detectNode(draft.id)
      if (!found.file) {
        toast.info(`${draft.name} has no .nvmrc or .node-version`)
      } else if (found.matched) {
        set("node", found.matched)
        toast.success(`${found.file} asks for ${found.requested} — pinned to Node ${found.matched}`)
      } else {
        toast.warning(
          `${found.file} asks for ${found.requested ?? "nothing"}, and no installed Node matches it`,
        )
      }
    } catch (e) {
      toast.error(`Couldn't read ${draft.name}'s Node version file: ${String(e)}`)
    } finally {
      setDetecting(false)
    }
  }

  const save = async () => {
    if (!draft) return
    setSaving(true)
    setSaveError(null)
    try {
      await update(draft)
      const saved = useProjects.getState().projects.find((p) => p.id === draft.id)
      toast.success(`Saved ${saved?.name ?? draft.name}`)
      closeDrawer()
    } catch (e) {
      const message = String(e)
      setSaveError(message)
      toast.error(`Couldn't save ${draft.name}: ${message}`)
    } finally {
      setSaving(false)
    }
  }

  const previewPrimary = draft
    ? `${
        draft.name
          .trim()
          .toLowerCase()
          .replace(/[^a-z0-9]+/g, "-")
          .replace(/^-+|-+$/g, "") || draft.name
      }.test`
    : ""

  return (
    <Sheet open={id !== null} onOpenChange={(o) => !o && closeDrawer()}>
      <SheetContent side="right" className="flex w-[430px] flex-col sm:max-w-none">
        {draft ? (
          <>
            <SheetHeader>
              <SheetTitle>{draft.name}</SheetTitle>
              <SheetDescription>project settings</SheetDescription>
            </SheetHeader>

            {/* Editable exactly where the daemon can persist a change:
                `UpdateProjectInput` carries the name, the PHP version, the SSL
                flag, the extra domains and the Node pin, and nothing else. Everything below
                is derived — the primary domain follows the name, the folder,
                document root and app type are fixed when the project is
                created — so it is shown, not offered. A field that discards
                what you type is worse than a value you can only read. */}
            <div className="flex min-h-0 flex-1 flex-col gap-5 overflow-y-auto px-4 py-2">
              <Section title="Identity">
                <Row label="Site name">
                  <Input
                    value={draft.name}
                    onChange={(e) => set("name", e.target.value)}
                    aria-label="Site name"
                  />
                </Row>
                <Row label="Domain">
                  <Fact value={previewPrimary} />
                </Row>
                <Row label="Folder">
                  <Fact value={draft.path} />
                </Row>
                <Row label="Doc root">
                  <Fact value={draft.root} />
                </Row>
                <Row label="App type">
                  <Fact value={draft.type ?? "Plain PHP"} mono={false} />
                </Row>
                <p className="text-[11.5px] leading-relaxed text-muted-foreground">
                  The primary domain is built from the site name, so renaming the
                  site moves it. The folder, document root and app type are set
                  when the project is created.
                </p>
              </Section>

              <Section title="Domains">
                <SiteDomains
                  primary={previewPrimary}
                  domains={draft.domains}
                  onChange={(next) => set("domains", next)}
                  ssl={draft.ssl}
                  disabled={saving}
                  error={saveError}
                />
              </Section>

              <Section title="Runtime">
                <Row label="PHP">
                  <PhpVersionSelect
                    value={draft.phpVer}
                    onChange={(v) => set("phpVer", v)}
                    label={`PHP version for ${draft.name}`}
                  />
                </Row>
                {phpWarning ? (
                  <p
                    role="status"
                    className="rounded-lg border border-warning/40 bg-warning/10 px-3 py-2 text-[11.5px] leading-relaxed text-foreground"
                  >
                    {phpWarning} You can still save.
                  </p>
                ) : null}
                <Row label="Node">
                  <div className="flex min-w-0 items-center gap-2">
                    <NodeVersionSelect
                      value={draft.node}
                      onChange={(v) => set("node", v)}
                      label={`Node version for ${draft.name}`}
                      disabled={saving}
                      className="min-w-0 flex-1"
                    />
                    <Button
                      variant="secondary"
                      size="sm"
                      disabled={saving || detecting}
                      onClick={() => void detectNode()}
                      title="Read the version from the project's .nvmrc or .node-version"
                    >
                      {detecting ? "Reading…" : "From .nvmrc"}
                    </Button>
                  </div>
                </Row>
                <Row label="Database">
                  <Fact
                    value={
                      draft.db === undefined
                        ? "none"
                        : `${draft.db} · ${engineInfo(draft.dbEngine ?? "mysql").label}`
                    }
                    mono={draft.db !== undefined}
                  />
                </Row>
                <Row label="SSL">
                  <Switch
                    checked={draft.ssl}
                    onCheckedChange={(v) => set("ssl", v)}
                    aria-label="Serve this project over HTTPS"
                  />
                </Row>
              </Section>

              {/* Keyed on the saved type, not the draft: workers are a
                  property of what the project is, and they apply at once. */}
              {project?.type === "Laravel" ? (
                <Section title="Workers">
                  <ProjectWorkers projectId={draft.id} name={draft.name} />
                </Section>
              ) : null}

              <Section title="URLs">
                <div className="rounded-lg bg-background p-2.5 font-mono text-[11.5px] text-primary">
                  <div>http://{previewPrimary}</div>
                  {draft.ssl && <div>https://{previewPrimary}</div>}
                  {/* Only the names that can actually be reached: a wildcard is
                      in the vhost and is not a URL anyone can open. */}
                  {draft.domains
                    .filter((d) => !isWildcard(d))
                    .map((d) => (
                      <div key={d}>http://{d}</div>
                    ))}
                </div>
              </Section>

              <Section title="What saving changes">
                <p className="text-[11.5px] leading-relaxed text-muted-foreground">
                  Renaming the site changes its primary domain, so Kaarrot
                  rewrites the hosts file and the virtual host and reissues the
                  certificate. Adding or removing a domain rewrites the hosts
                  file and the virtual host. Changing PHP or SSL rewrites the
                  virtual host. All of these reload the web servers. The Node
                  version only changes which Node runs this project's npm, npx,
                  yarn, pnpm and bun commands. Nothing else on this page is
                  written.
                </p>
              </Section>
            </div>

            <SheetFooter className="flex-row justify-end gap-2">
              <Button variant="secondary" onClick={closeDrawer}>
                Cancel
              </Button>
              <Button disabled={saving} onClick={() => void save()}>
                {saving ? "Saving…" : "Save changes"}
              </Button>
            </SheetFooter>
          </>
        ) : null}
      </SheetContent>
    </Sheet>
  )
}
