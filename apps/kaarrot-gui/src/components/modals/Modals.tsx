import { useEffect, useState } from "react"
import type { ReactNode } from "react"
import { toast } from "sonner"
import { AlertTriangle, Check, Copy } from "lucide-react"
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
  DialogDescription,
  DialogFooter,
} from "@/components/ui/dialog"
import { Button } from "@/components/ui/button"
import { Input } from "@/components/ui/input"
import { Textarea } from "@/components/ui/textarea"
import { Switch } from "@/components/ui/switch"
import { Label } from "@/components/ui/label"
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select"
import { Skeleton } from "@/components/ui/skeleton"
import { Spinner } from "@/components/ui/spinner"
import { Progress } from "@/components/ui/progress"
import { Unavailable } from "@/components/shell/Panel"
import { PhpVersionSelect } from "@/components/shell/PhpVersionSelect"
import { useUI } from "@/store/ui"
import type { ModalKind } from "@/store/ui"
import { useProjects } from "@/store/projects"
import { usePhp } from "@/store/php"
import {
  appTypeKey,
  serviceConfig,
  services,
  ssl,
  subscribeAppInstallEvents,
  type AppInstallProgress,
  type ProjectSetupInfo,
  type ProjectWarningInfo,
} from "@/lib/ipc"
import { openProjectFlow } from "@/lib/projectSignals"
import { defaultProjectsFolder, joinPath, pickFolder } from "@/lib/folders"
import type {
  CertDetails,
  LaravelDatabase,
  LaravelJsRuntime,
  LaravelSetupOptions,
  LaravelStarterKit,
  ProjectType,
  WordPressSetupOptions,
} from "@/lib/types"

type M<K extends string> = Extract<NonNullable<ModalKind>, { kind: K }>
type Close = () => void

const KV = ({ k, v }: { k: string; v: string }) => (
  <div className="grid grid-cols-[140px_1fr] gap-2 border-b border-border py-1.5 last:border-0">
    <span className="text-muted-foreground">{k}</span>
    <span className="truncate font-mono text-foreground">{v}</span>
  </div>
)

function ConfirmModal({ modal, close }: { modal: M<"confirm">; close: Close }) {
  return (
    <DialogContent className="sm:max-w-md">
      <DialogHeader>
        <DialogTitle className="flex items-center gap-2">
          <AlertTriangle className="size-4 text-destructive" /> Are you sure?
        </DialogTitle>
        <DialogDescription>{modal.text}</DialogDescription>
      </DialogHeader>
      <DialogFooter>
        <Button variant="secondary" onClick={close}>
          Cancel
        </Button>
        <Button
          variant="destructive"
          onClick={() => {
            modal.onConfirm()
            close()
          }}
        >
          {modal.confirmLabel}
        </Button>
      </DialogFooter>
    </DialogContent>
  )
}

function ConfigEditorModal({ modal, close }: { modal: M<"configEditor">; close: Close }) {
  const [text, setText] = useState("")
  const [loading, setLoading] = useState(true)
  const [loadError, setLoadError] = useState<string | null>(null)
  const [saving, setSaving] = useState(false)
  const [saveError, setSaveError] = useState<string | null>(null)
  const isPhp = modal.service === "php"

  useEffect(() => {
    let alive = true
    serviceConfig
      .read(modal.service)
      .then((content) => {
        if (!alive) return
        setText(content)
        setLoading(false)
      })
      .catch((e: unknown) => {
        if (!alive) return
        setLoadError(String(e))
        setLoading(false)
      })
    return () => {
      alive = false
    }
  }, [modal.service])

  const save = async () => {
    setSaving(true)
    setSaveError(null)
    try {
      await serviceConfig.write(modal.service, text)
    } catch (e) {
      setSaving(false)
      setSaveError(String(e))
      return
    }
    try {
      const after = await services.restart(modal.service)
      if (after.status === "running") {
        toast.success(`Saved — ${modal.service} restarted with the new config`)
      } else {
        toast.success(`Saved — ${modal.service} isn't running, so the new config applies when it next starts`)
      }
    } catch (e) {
      toast.warning(
        `Saved, but ${modal.service} didn't restart: ${String(e)} — restart it from the Services list to apply the change.`,
      )
    }
    setSaving(false)
    close()
  }

  return (
    <DialogContent className="sm:max-w-2xl">
      <DialogHeader>
        <DialogTitle className="font-mono text-primary">
          {isPhp ? "php.ini overrides" : `${modal.service} config`}
        </DialogTitle>
        <DialogDescription>
          {isPhp
            ? "Only the settings you add here change. PHP reads them after the php.ini Kaarrot generates, for every PHP version — on your sites and on the command line."
            : "Saved as a user override — the config Kaarrot generates stays pristine."}
        </DialogDescription>
      </DialogHeader>

      {loading ? (
        <Skeleton className="min-h-[300px] rounded-lg" aria-busy />
      ) : loadError ? (
        <Unavailable title={`Kaarrot can't edit the ${modal.service} config`}>
          {loadError}
        </Unavailable>
      ) : (
        <>
          <Textarea
            value={text}
            onChange={(e) => {
              setText(e.target.value)
              setSaveError(null)
            }}
            aria-label={isPhp ? "php.ini overrides" : `${modal.service} configuration`}
            aria-invalid={saveError ? true : undefined}
            placeholder={isPhp ? "memory_limit = 512M\nupload_max_filesize = 128M\npost_max_size = 128M" : undefined}
            className="max-h-[50vh] min-h-[300px] font-mono text-[12px]"
          />
          {saveError ? (
            <p role="alert" className="text-[12px] text-destructive">
              Not saved — {saveError}
            </p>
          ) : text.trim() === "" ? (
            <p className="text-[11.5px] text-muted-foreground">
              {isPhp
                ? "No overrides yet — PHP runs on Kaarrot's defaults. Add one setting per line, as name = value."
                : "There's no config on disk yet — saving writes a new override file."}
            </p>
          ) : null}
        </>
      )}

      <DialogFooter>
        <Button variant="secondary" onClick={close}>
          {loadError ? "Close" : "Cancel"}
        </Button>
        {loadError ? null : (
          <Button disabled={loading || saving} onClick={() => void save()}>
            {saving ? "Saving…" : "Save & restart"}
          </Button>
        )}
      </DialogFooter>
    </DialogContent>
  )
}

function CertViewerModal({ modal, close }: { modal: M<"certViewer">; close: Close }) {
  const [details, setDetails] = useState<CertDetails | null>(null)
  const [error, setError] = useState(false)

  useEffect(() => {
    let alive = true
    ssl
      .details(modal.host)
      .then((d) => alive && setDetails(d))
      .catch(() => alive && setError(true))
    return () => {
      alive = false
    }
  }, [modal.host])

  return (
    <DialogContent className="sm:max-w-lg">
      <DialogHeader>
        <DialogTitle>Certificate — {modal.host}</DialogTitle>
      </DialogHeader>
      <div className="text-[12px]">
        {details ? (
          <>
            <KV k="Issuer" v={details.issuer} />
            <KV k="Subject" v={details.subject} />
            <KV k="Valid from" v={details.validFrom} />
            <KV k="Valid to" v={details.validTo} />
            <KV k="Serial" v={details.serial} />
            <KV k="Fingerprint" v={details.fingerprint} />
          </>
        ) : error ? (
          <div className="py-2 text-muted-foreground">Couldn't read this certificate.</div>
        ) : (
          <div className="py-2 text-muted-foreground">Loading…</div>
        )}
      </div>
      <DialogFooter>
        <Button variant="secondary" onClick={close}>
          Close
        </Button>
      </DialogFooter>
    </DialogContent>
  )
}

const LOCATION_KEY = "kaarrot.newProject.location"
const TEMPLATES: { label: string; type: ProjectType; desc: string }[] = [
  { label: "Blank", type: "Plain PHP", desc: "An empty PHP project" },
  { label: "Laravel", type: "Laravel", desc: "laravel new, with options" },
  { label: "WordPress", type: "WordPress", desc: "WordPress core + DB" },
  { label: "Symfony", type: "Symfony", desc: "symfony new" },
  { label: "CakePHP", type: "CakePHP", desc: "CakePHP app skeleton" },
  { label: "Drupal", type: "Drupal", desc: "Drupal recommended project" },
]

function OptionRow({ label, hint, children }: { label: string; hint?: string; children: ReactNode }) {
  return (
    <div className="flex items-center gap-3">
      <div className="flex min-w-0 flex-1 flex-col">
        <Label className="text-[12px]">{label}</Label>
        {hint ? <span className="text-[11px] text-muted-foreground">{hint}</span> : null}
      </div>
      <div className="shrink-0">{children}</div>
    </div>
  )
}

function OptionSelect<T extends string>({
  value,
  onChange,
  options,
  label,
  disabled,
}: {
  value: T
  onChange: (v: T) => void
  options: readonly { value: T; label: string }[]
  label: string
  disabled?: boolean
}) {
  return (
    <Select value={value} onValueChange={(v) => v && onChange(v as T)} disabled={disabled}>
      <SelectTrigger size="sm" aria-label={label} className="w-[168px]">
        <SelectValue />
      </SelectTrigger>
      <SelectContent>
        {options.map((o) => (
          <SelectItem key={o.value} value={o.value}>
            {o.label}
          </SelectItem>
        ))}
      </SelectContent>
    </Select>
  )
}

const STARTER_KITS: readonly { value: LaravelStarterKit; label: string }[] = [
  { value: "none", label: "None" },
  { value: "react", label: "React" },
  { value: "vue", label: "Vue" },
  { value: "livewire", label: "Livewire" },
  { value: "svelte", label: "Svelte" },
]
const LARAVEL_DATABASES: readonly { value: LaravelDatabase; label: string }[] = [
  { value: "mysql", label: "MySQL" },
  { value: "mariadb", label: "MariaDB" },
  { value: "sqlite", label: "SQLite" },
  { value: "pgsql", label: "PostgreSQL" },
  { value: "sqlsrv", label: "SQL Server" },
]
const JS_RUNTIMES: readonly { value: LaravelJsRuntime; label: string }[] = [
  { value: "skip", label: "Skip" },
  { value: "npm", label: "npm" },
  { value: "bun", label: "Bun" },
]

const WP_VERSION_RE = /^\d+(\.\d+)*$/

function LaravelOptionsPanel({
  value,
  onChange,
}: {
  value: LaravelSetupOptions
  onChange: (v: LaravelSetupOptions) => void
}) {
  const set = <K extends keyof LaravelSetupOptions>(key: K, v: LaravelSetupOptions[K]) =>
    onChange({ ...value, [key]: v })
  const hasKit = value.starter_kit !== "none"
  return (
    <div className="flex flex-col gap-2.5 rounded-xl border border-border bg-secondary p-3">
      <OptionRow label="Starter kit" hint="Scaffolds auth and a frontend stack">
        <OptionSelect
          value={value.starter_kit}
          onChange={(v) => set("starter_kit", v)}
          options={STARTER_KITS}
          label="Laravel starter kit"
        />
      </OptionRow>
      <OptionRow
        label="Authentication"
        hint={hasKit ? undefined : "Needs a starter kit"}
      >
        <OptionSelect
          value={value.auth}
          onChange={(v) => set("auth", v)}
          options={[
            { value: "laravel", label: "Built-in" },
            { value: "work_os", label: "WorkOS" },
          ]}
          label="Laravel authentication provider"
          disabled={!hasKit}
        />
      </OptionRow>
      {value.starter_kit === "livewire" ? (
        <OptionRow label="Livewire class components">
          <Switch
            checked={value.livewire_class_components}
            onCheckedChange={(v) => set("livewire_class_components", v)}
            aria-label="Use Livewire class components"
          />
        </OptionRow>
      ) : null}
      <OptionRow label="Teams" hint="Where the starter kit supports it">
        <Switch
          checked={value.teams}
          onCheckedChange={(v) => set("teams", v)}
          aria-label="Enable team support"
          disabled={!hasKit}
        />
      </OptionRow>
      <OptionRow label="Tests">
        <OptionSelect
          value={value.testing}
          onChange={(v) => set("testing", v)}
          options={[
            { value: "pest", label: "Pest" },
            { value: "php_unit", label: "PHPUnit" },
          ]}
          label="Laravel testing framework"
        />
      </OptionRow>
      <OptionRow label="Database driver" hint="Written into the app's .env">
        <OptionSelect
          value={value.database}
          onChange={(v) => set("database", v)}
          options={LARAVEL_DATABASES}
          label="Laravel database driver"
        />
      </OptionRow>
      <OptionRow label="Frontend" hint="Installs and builds assets — slow">
        <OptionSelect
          value={value.js}
          onChange={(v) => set("js", v)}
          options={JS_RUNTIMES}
          label="Frontend package manager"
        />
      </OptionRow>
      <OptionRow label="Initialise a git repository">
        <Switch
          checked={value.git}
          onCheckedChange={(v) => set("git", v)}
          aria-label="Initialise a git repository"
        />
      </OptionRow>
      <OptionRow label="Laravel Boost">
        <Switch
          checked={value.boost}
          onCheckedChange={(v) => set("boost", v)}
          aria-label="Install Laravel Boost"
        />
      </OptionRow>
    </div>
  )
}

function WordPressOptionsPanel({
  coreVersion,
  onCoreVersion,
  prettyPermalinks,
  onPrettyPermalinks,
  versionError,
}: {
  coreVersion: string
  onCoreVersion: (v: string) => void
  prettyPermalinks: boolean
  onPrettyPermalinks: (v: boolean) => void
  versionError: string | null
}) {
  return (
    <div className="flex flex-col gap-2.5 rounded-xl border border-border bg-secondary p-3">
      <OptionRow label="Core version" hint="Leave blank for the latest release">
        <Input
          value={coreVersion}
          onChange={(e) => onCoreVersion(e.target.value)}
          placeholder="latest"
          aria-label="WordPress core version"
          aria-invalid={versionError !== null}
          className="w-[168px] font-mono"
        />
      </OptionRow>
      {versionError ? (
        <p role="alert" className="text-[11.5px] text-destructive">
          {versionError}
        </p>
      ) : null}
      <OptionRow label="Pretty permalinks" hint="/%postname%/ instead of ?p=123">
        <Switch
          checked={prettyPermalinks}
          onCheckedChange={onPrettyPermalinks}
          aria-label="Use pretty permalinks"
        />
      </OptionRow>
    </div>
  )
}

const DEFAULT_LARAVEL: LaravelSetupOptions = {
  starter_kit: "none",
  auth: "laravel",
  livewire_class_components: false,
  teams: false,
  testing: "pest",
  database: "mysql",
  js: "skip",
  git: false,
  boost: false,
}

function CopyableValue({ label, value }: { label: string; value: string }) {
  const [copied, setCopied] = useState(false)
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(value)
      setCopied(true)
      setTimeout(() => setCopied(false), 1500)
    } catch (e) {
      toast.error(
        `Kaarrot couldn't reach the clipboard: ${String(e)} — select the value and copy it by hand.`,
      )
    }
  }
  return (
    <div className="grid grid-cols-[104px_1fr_auto] items-center gap-2 border-b border-border py-1.5 last:border-0">
      <span className="text-[11.5px] text-muted-foreground">{label}</span>
      <span className="truncate font-mono text-[12px] select-text">{value}</span>
      <Button
        variant="outline"
        size="icon-sm"
        aria-label={copied ? `${label} copied` : `Copy ${label}`}
        onClick={() => void copy()}
      >
        {copied ? <Check /> : <Copy />}
      </Button>
    </div>
  )
}

interface CreateOutcome {
  domain: string
  warnings: ProjectWarningInfo[]
  setup: ProjectSetupInfo | null
}

function carriesCredentials(setup: ProjectSetupInfo | null): boolean {
  return setup !== null && (setup.adminUsername !== null || setup.adminPassword !== null)
}

function CreateOutcomePanel({ outcome }: { outcome: CreateOutcome }) {
  const setup = outcome.setup
  const hasCredentials = carriesCredentials(setup)
  return (
    <div className="flex max-h-[65vh] flex-col gap-2.5 overflow-y-auto">
      {outcome.warnings.map((w, i) => (
        <div
          key={`${i}-${w.message}`}
          className="flex gap-2 rounded-xl border border-warning/40 bg-warning/10 p-3"
        >
          <AlertTriangle className="mt-px size-4 shrink-0 text-warning" aria-hidden />
          <p className="min-w-0 text-[11.5px] leading-relaxed text-foreground select-text">
            {w.message}
          </p>
        </div>
      ))}
      {setup ? (
        <div className="flex flex-col gap-2 rounded-xl border border-border bg-secondary p-3">
          <p className="text-[11.5px] leading-relaxed select-text">{setup.message}</p>
          {hasCredentials ? (
            <>
              <p className="text-[11px] text-muted-foreground">
                Shown once. Kaarrot doesn't store these — copy them before you close this.
              </p>
              {setup.adminUsername !== null ? (
                <CopyableValue label="Admin user" value={setup.adminUsername} />
              ) : null}
              {setup.adminPassword !== null ? (
                <CopyableValue label="Admin password" value={setup.adminPassword} />
              ) : null}
            </>
          ) : null}
        </div>
      ) : null}
    </div>
  )
}

function CreateProgressPanel({ progress }: { progress: AppInstallProgress | null }) {
  return (
    <div className="flex flex-col gap-2.5 rounded-xl border border-border bg-secondary p-3">
      <div className="flex items-center gap-2">
        <Spinner className="size-3.5 shrink-0 text-primary" />
        <span className="min-w-0 flex-1 truncate text-[12px]">
          {progress ? progress.message : "Creating the project…"}
        </span>
        {progress ? (
          <span className="shrink-0 font-mono text-[11px] text-muted-foreground">
            {progress.percent}%
          </span>
        ) : null}
      </div>
      {progress ? <Progress value={progress.percent} aria-label="Install progress" /> : null}
      <p className="text-[11px] leading-relaxed text-muted-foreground">
        A Laravel or WordPress project downloads and installs its own
        dependencies — this can take several minutes.
      </p>
    </div>
  )
}

function NewProjectModal({
  close,
  onBusyChange,
}: {
  close: Close
  onBusyChange: (busy: boolean) => void
}) {
  const createProject = useProjects((s) => s.create)
  const phpVersions = usePhp((s) => s.versions)
  const activePhp = usePhp((s) => s.active)
  const [name, setName] = useState("")
  const [type, setType] = useState<ProjectType>("Laravel")
  const [php, setPhp] = useState("")
  const [ssl, setSsl] = useState(true)
  const [busy, setBusyState] = useState(false)
  const [progress, setProgress] = useState<AppInstallProgress | null>(null)
  const [outcome, setOutcome] = useState<CreateOutcome | null>(null)
  const [laravel, setLaravel] = useState<LaravelSetupOptions>(DEFAULT_LARAVEL)
  const [wpCoreVersion, setWpCoreVersion] = useState("")
  const [wpPrettyPermalinks, setWpPrettyPermalinks] = useState(true)
  const [location, setLocation] = useState(() => localStorage.getItem(LOCATION_KEY) ?? "")
  const [defaultLocation, setDefaultLocation] = useState("")
  const slug = name.trim().toLowerCase().replace(/\s+/g, "-")
  const chosenPhp = php || activePhp || phpVersions[0]?.ver || ""
  const noPhp = phpVersions.length === 0

  const setBusy = (value: boolean) => {
    setBusyState(value)
    onBusyChange(value)
  }

  useEffect(() => {
    let unlisten: (() => void) | undefined
    let cancelled = false
    void subscribeAppInstallEvents(setProgress)
      .then((u) => {
        if (cancelled) u()
        else unlisten = u
      })
      .catch(() => { /* nothing to do */ })
    return () => {
      cancelled = true
      unlisten?.()
    }
  }, [])

  useEffect(() => {
    void defaultProjectsFolder()
      .then(setDefaultLocation)
      .catch(() => { /* nothing to do */ })
  }, [])

  const chosenLocation = location.trim()
  const folderPreview = slug ? joinPath(chosenLocation || defaultLocation || "~/Kaarrot", slug) : ""

  const browseLocation = async () => {
    try {
      const picked = await pickFolder(
        "Where should the project folder go?",
        chosenLocation || defaultLocation || undefined,
      )
      if (picked) setLocation(picked)
    } catch (e) {
      toast.error(`Kaarrot couldn't open the folder picker: ${String(e)}`)
    }
  }

  const shownProgress = progress?.appType === appTypeKey(type) ? progress : null

  const trimmedCoreVersion = wpCoreVersion.trim()
  const coreVersionError =
    type === "WordPress" && trimmedCoreVersion !== "" && !WP_VERSION_RE.test(trimmedCoreVersion)
      ? "Use a version number like 6.5.2, or leave it blank for the latest release."
      : null

  const wordpressOptions = (): WordPressSetupOptions => ({
    install_mode: "wizard",
    pretty_permalinks: wpPrettyPermalinks,
    ...(trimmedCoreVersion === "" ? {} : { core_version: trimmedCoreVersion }),
  })

  const submit = async () => {
    setBusy(true)
    setProgress(null)
    const flow = openProjectFlow(null)
    try {
      let created
      try {
        created = await createProject({
          name: name.trim(),
          phpVersion: chosenPhp,
          type,
          ssl,
          ...(type === "Laravel" ? { laravel } : {}),
          ...(type === "WordPress" ? { wordpress: wordpressOptions() } : {}),
          ...(chosenLocation ? { rootPath: joinPath(chosenLocation, slug) } : {}),
        })
        if (chosenLocation) localStorage.setItem(LOCATION_KEY, chosenLocation)
        else localStorage.removeItem(LOCATION_KEY)
      } catch (e) {
        toast.error(String(e))
        return
      }
      flow.identify(created.url)
      const settled = await flow.settle()
      if (settled.warnings.length === 0 && !carriesCredentials(settled.setup)) {
        toast.success(settled.setup?.message ?? `Created ${created.url}`)
        close()
        return
      }
      setOutcome({ domain: created.url, warnings: settled.warnings, setup: settled.setup })
    } finally {
      setBusy(false)
      flow.release()
    }
  }

  if (outcome) {
    const clean = outcome.warnings.length === 0
    return (
      <DialogContent className="sm:max-w-xl">
        <DialogHeader>
          <DialogTitle>{clean ? `Created ${outcome.domain}` : "Created, with warnings"}</DialogTitle>
          <DialogDescription>
            {clean
              ? `${outcome.domain} is ready.`
              : `${outcome.domain} was created, but Kaarrot couldn't finish everything.`}
          </DialogDescription>
        </DialogHeader>
        <CreateOutcomePanel outcome={outcome} />
        <DialogFooter>
          <Button onClick={close}>Done</Button>
        </DialogFooter>
      </DialogContent>
    )
  }

  if (busy) {
    return (
      <DialogContent className="sm:max-w-xl" showCloseButton={false}>
        <DialogHeader>
          {/* The project's *name*, not `{slug}.test`: the daemon slugifies with
              its own rules, and a heading that names an address this side
              guessed would be wrong for something as ordinary as `Foo_Bar`. The
              real domain is shown when the daemon has said what it is. */}
          <DialogTitle>Creating {name.trim()}</DialogTitle>
          <DialogDescription>
            Kaarrot is scaffolding the site and writing its virtual host.
          </DialogDescription>
        </DialogHeader>
        <CreateProgressPanel progress={shownProgress} />
        <DialogFooter>
          {/* No Cancel: the engine has no way to stop a create once it has
              started, and a button that only closed the dialog would claim it
              had. */}
          <Button disabled>Creating…</Button>
        </DialogFooter>
      </DialogContent>
    )
  }

  return (
    <DialogContent className="sm:max-w-xl">
      <DialogHeader>
        <DialogTitle>New project</DialogTitle>
        <DialogDescription>
          Creates a pretty URL and a virtual host locally.
        </DialogDescription>
      </DialogHeader>
      {/* `-mx-3 px-3`: room for the switches' enlarged hit area
          (`after:-inset-x-3`, 12px either side). Flush against the edge of a
          scrolling box it overflowed by exactly that much, and a horizontal
          scrollbar appeared under the form (measured). The negative margin
          keeps the content where it was. */}
      <div className="-mx-3 flex max-h-[65vh] flex-col gap-3 overflow-y-auto px-3">
        <div className="flex flex-col gap-1.5">
          <Label>Project name</Label>
          <Input
            value={name}
            onChange={(e) => setName(e.target.value)}
            placeholder="my-app"
          />
          <span className="font-mono text-[11px] text-muted-foreground">
            {slug || "my-app"}.test
          </span>
        </div>
        <div className="flex flex-col gap-1.5">
          <Label htmlFor="new-project-location">Location</Label>
          <div className="flex gap-2">
            <Input
              id="new-project-location"
              value={location}
              onChange={(e) => setLocation(e.target.value)}
              placeholder={defaultLocation || "~/Kaarrot"}
              className="min-w-0 flex-1 font-mono text-[12px]"
            />
            <Button variant="secondary" onClick={() => void browseLocation()}>
              Browse…
            </Button>
          </div>
          <span className="font-mono text-[11px] break-all text-muted-foreground">
            {folderPreview ? `Folder: ${folderPreview}` : "The project gets its own folder here."}
          </span>
        </div>
        <div className="grid grid-cols-2 gap-2">
          {TEMPLATES.map((t) => (
            <button
              key={t.label}
              onClick={() => setType(t.type)}
              className={`rounded-lg border p-2.5 text-left transition-colors ${
                type === t.type
                  ? "border-primary bg-primary/10"
                  : "border-border bg-secondary hover:border-primary"
              }`}
            >
              <div className="text-[12.5px] font-semibold">{t.label}</div>
              <div className="text-[11px] text-muted-foreground">{t.desc}</div>
            </button>
          ))}
        </div>
        <div className="flex items-center gap-3">
          <Label className="w-16">PHP</Label>
          <PhpVersionSelect
            value={chosenPhp}
            onChange={setPhp}
            label="PHP version for the new project"
          />
          <div className="flex-1" />
          <Label htmlFor="new-project-ssl">SSL</Label>
          <Switch id="new-project-ssl" checked={ssl} onCheckedChange={setSsl} />
        </div>
        {type === "Laravel" ? (
          <LaravelOptionsPanel value={laravel} onChange={setLaravel} />
        ) : null}
        {type === "WordPress" ? (
          <WordPressOptionsPanel
            coreVersion={wpCoreVersion}
            onCoreVersion={setWpCoreVersion}
            prettyPermalinks={wpPrettyPermalinks}
            onPrettyPermalinks={setWpPrettyPermalinks}
            versionError={coreVersionError}
          />
        ) : null}
        {noPhp ? (
          <p className="text-[11.5px] text-muted-foreground">
            Kaarrot needs a PHP runtime before it can serve a project.
          </p>
        ) : null}
      </div>
      <DialogFooter>
        <Button variant="secondary" onClick={close}>
          Cancel
        </Button>
        {/* `submit` reports every outcome itself — in this dialog while it can,
            and in a toast once it closes — so the promise is explicitly
            discarded rather than surfaced further. */}
        <Button
          disabled={!slug || noPhp || coreVersionError !== null}
          onClick={() => void submit()}
        >
          Create project
        </Button>
      </DialogFooter>
    </DialogContent>
  )
}

export function Modals() {
  const modal = useUI((s) => s.modal)
  const close = useUI((s) => s.closeModal)
  const [locked, setLocked] = useState(false)
  if (!modal) return null
  return (
    <Dialog open onOpenChange={(o) => !o && !locked && close()}>
      {modal.kind === "confirm" && <ConfirmModal modal={modal} close={close} />}
      {modal.kind === "configEditor" && (
        <ConfigEditorModal key={modal.service} modal={modal} close={close} />
      )}
      {modal.kind === "certViewer" && <CertViewerModal modal={modal} close={close} />}
      {modal.kind === "newProject" && (
        <NewProjectModal close={close} onBusyChange={setLocked} />
      )}
    </Dialog>
  )
}
