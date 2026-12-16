import type {
  BundledBinary,
  CertDetails,
  CertState,
  DatabaseInfo,
  DbClient,
  DbEngine,
  Diagnosis,
  JobProgress,
  JobState,
  LaravelSetupOptions,
  LogLevel,
  LogLine,
  MailMessage,
  PhpCompatibility,
  PhpExtension,
  PhpVersion,
  Project,
  ProjectType,
  ServiceStatus,
  Severity,
  SslCert,
  SystemMetrics,
  WordPressSetupOptions,
  Worker,
  WorkerKind,
  WorkerState,
} from "@/lib/types"

async function invoke<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  const { invoke: tauriInvoke } = await import("@tauri-apps/api/core")
  return tauriInvoke<T>(cmd, args)
}

type UnlistenFn = () => void

async function listen<T>(event: string, handler: (payload: T) => void): Promise<UnlistenFn> {
  try {
    const { listen: tauriListen } = await import("@tauri-apps/api/event")
    return await tauriListen<T>(event, (e) => handler(e.payload))
  } catch {
    return () => {}
  }
}

async function subscribeGroup(
  register: (sub: (p: Promise<UnlistenFn>) => Promise<void>) => Promise<void>,
): Promise<UnlistenFn> {
  const subs: UnlistenFn[] = []
  const unlistenAll = () => subs.forEach((u) => u())
  try {
    await register(async (p) => {
      subs.push(await p)
    })
  } catch (e) {
    unlistenAll()
    throw e
  }
  return unlistenAll
}

interface RawServiceStatus {
  name: string
  display_name: string
  running: boolean
  port: number | null
  pid: number | null
  memory_mb: number | null
  uptime_secs: number | null
  version: string | null
  conflict: boolean
}

interface RawLogLine {
  service: string
  level: string
  message: string
  timestamp: string
}

interface RawServiceError {
  name: string
  message: string
}

interface RawBulkResult {
  statuses: RawServiceStatus[]
  errors: RawServiceError[]
}

interface RawProject {
  id: string
  name: string
  domain: string
  php_version: string
  root_path: string
  ssl_enabled: boolean
  public_dir: string | null
  app_type: string
  created_database: string | null
  created_database_engine?: DbEngine | null
  setup_options: string | null
  install_status: string
  extra_domains?: string[]
  node_version?: string | null
  created_at: string
  updated_at: string
}

export function toService(r: RawServiceStatus): ServiceStatus {
  return {
    id: r.name,
    name: r.display_name || r.name,
    port: r.port ?? 0,
    status: r.running ? "running" : "stopped",
    cpu: 0,
    mem: r.memory_mb ?? 0,
    uptime: r.uptime_secs ?? 0,
    auto: false,
    installed: true,
    conflict: r.conflict,
  }
}

function toLevel(level: string): LogLevel {
  switch (level.trim().toLowerCase()) {
    case "debug":
    case "trace":
      return "DEBUG"
    case "notice":
      return "NOTICE"
    case "warn":
    case "warning":
      return "WARN"
    case "error":
    case "err":
    case "fatal":
    case "crit":
    case "critical":
    case "emerg":
    case "emergency":
    case "alert":
      return "ERROR"
    default:
      return "INFO"
  }
}

export function toLogLine(r: RawLogLine): LogLine {
  return { time: r.timestamp, svc: r.service, level: toLevel(r.level), msg: r.message }
}

const APP_TYPE_TO_UI: Record<string, ProjectType> = {
  blank: "Plain PHP",
  laravel: "Laravel",
  wordpress: "WordPress",
  symfony: "Symfony",
  cakephp: "CakePHP",
  drupal: "Drupal",
}
const UI_TO_APP_TYPE: Record<ProjectType, string> = {
  "Plain PHP": "blank",
  Laravel: "laravel",
  WordPress: "wordpress",
  Symfony: "symfony",
  CakePHP: "cakephp",
  Drupal: "drupal",
}

export function toProject(r: RawProject): Project {
  return {
    id: r.id,
    name: r.name,
    url: r.domain,
    domains: r.extra_domains ?? [],
    path: r.root_path,
    phpVer: r.php_version,
    server: "Apache",
    root: r.public_dir ?? "/",
    type: APP_TYPE_TO_UI[r.app_type] ?? "Plain PHP",
    db: r.created_database ?? undefined,
    dbEngine: r.created_database
      ? (r.created_database_engine ?? "mysql")
      : undefined,
    ssl: r.ssl_enabled,
    node: r.node_version ?? undefined,
  }
}

export const meta = {
  version: async (): Promise<string> => {
    try {
      return await invoke<string>("version")
    } catch {
      const { getVersion } = await import("@tauri-apps/api/app")
      return await getVersion()
    }
  },
}

type RawDaemonLink =
  | { state: "connected"; daemon_version: string; same_version: boolean; same_build: boolean }
  | { state: "reconnecting"; attempt: number; last_error: string | null }
  | { state: "stopped" }

export type DaemonLink =
  | { state: "connected"; daemonVersion: string; sameVersion: boolean; sameBuild: boolean }
  | { state: "reconnecting"; attempt: number; lastError: string | null }
  | { state: "stopped" }

function toDaemonLink(r: RawDaemonLink): DaemonLink {
  switch (r.state) {
    case "connected":
      return {
        state: "connected",
        daemonVersion: r.daemon_version,
        sameVersion: r.same_version,
        sameBuild: r.same_build,
      }
    case "reconnecting":
      return { state: "reconnecting", attempt: r.attempt, lastError: r.last_error ?? null }
    case "stopped":
      return { state: "stopped" }
  }
}

export const daemon = {
  link: () => invoke<RawDaemonLink>("daemon_link").then(toDaemonLink),
  reconnect: () => invoke<null>("daemon_reconnect"),
  restart: () => invoke<null>("daemon_restart"),
}

export async function subscribeDaemonLink(handler: (link: DaemonLink) => void): Promise<UnlistenFn> {
  return listen<RawDaemonLink>("daemon:link", (r) => handler(toDaemonLink(r)))
}

interface RawUpdateStatus {
  current: string
  latest_stable: string | null
  latest_edge: string | null
  channel: "stable" | "edge"
  available: boolean
  target: string | null
  ahead_of_stable: boolean
  source: "live" | "cached"
  checked_at_epoch: number | null
  blocked_reason: string | null
}

export interface UpdateStatus {
  current: string
  latestStable: string | null
  latestEdge: string | null
  channel: "stable" | "edge"
  available: boolean
  target: string | null
  aheadOfStable: boolean
  source: "live" | "cached"
  checkedAt: number | null
  blockedReason: string | null
}

function toUpdateStatus(r: RawUpdateStatus): UpdateStatus {
  return {
    current: r.current,
    latestStable: r.latest_stable ?? null,
    latestEdge: r.latest_edge ?? null,
    channel: r.channel,
    available: r.available,
    target: r.target ?? null,
    aheadOfStable: r.ahead_of_stable,
    source: r.source,
    checkedAt: r.checked_at_epoch == null ? null : r.checked_at_epoch * 1000,
    blockedReason: r.blocked_reason ?? null,
  }
}

export const updates = {
  cached: () => invoke<RawUpdateStatus>("cached_update_status").then(toUpdateStatus),
  check: () => invoke<RawUpdateStatus>("check_update").then(toUpdateStatus),
}

export interface ServiceFailure {
  name: string
  message: string
}

export interface BulkResult {
  statuses: ServiceStatus[]
  errors: ServiceFailure[]
}

function toBulkResult(r: RawBulkResult): BulkResult {
  return {
    statuses: r.statuses.map(toService),
    errors: r.errors.map((e) => ({ name: e.name, message: e.message })),
  }
}

export const services = {
  status: () => invoke<RawServiceStatus[]>("get_status").then((v) => v.map(toService)),
  start: (name: string) => invoke<RawServiceStatus>("start_service", { name }).then(toService),
  stop: (name: string) => invoke<RawServiceStatus>("stop_service", { name }).then(toService),
  restart: (name: string) => invoke<RawServiceStatus>("restart_service", { name }).then(toService),
  startAll: () => invoke<RawBulkResult>("start_all").then(toBulkResult),
  stopAll: () => invoke<RawBulkResult>("stop_all").then(toBulkResult),
}

export interface ServiceEventHandlers {
  started?: (s: ServiceStatus) => void
  stopped?: (s: ServiceStatus) => void
  metrics?: (list: ServiceStatus[]) => void
  log?: (l: LogLine) => void
}

export async function subscribeServiceEvents(h: ServiceEventHandlers): Promise<UnlistenFn> {
  return subscribeGroup(async (sub) => {
    if (h.started)
      await sub(listen<RawServiceStatus>("service:started", (p) => h.started!(toService(p))))
    if (h.stopped)
      await sub(listen<RawServiceStatus>("service:stopped", (p) => h.stopped!(toService(p))))
    if (h.metrics)
      await sub(listen<RawServiceStatus[]>("service:metrics", (p) => h.metrics!(p.map(toService))))
    if (h.log) await sub(listen<RawLogLine>("service:log", (p) => h.log!(toLogLine(p))))
  })
}

export interface CreateProjectArgs {
  name: string
  phpVersion: string
  type: ProjectType
  ssl: boolean
  domains?: string[]
  laravel?: LaravelSetupOptions
  wordpress?: WordPressSetupOptions
  rootPath?: string
}

export interface UpdateProjectArgs {
  id: string
  name?: string
  phpVersion?: string
  ssl?: boolean
  domains?: string[]
  node?: string
}

export interface NodeDetection {
  file: string | null
  requested: string | null
  matched: string | null
  nodeVersion: string | null
}

interface RawNodeDetection {
  file: string | null
  requested: string | null
  matched: string | null
  node_version: string | null
}

interface RawPhpCompatibility {
  php_version: string
  compatible: boolean
  declared: string | null
  resolved_min: string | null
  warning: string | null
}

export const projects = {
  list: () => invoke<RawProject[]>("get_projects").then((v) => v.map(toProject)),

  create: (args: CreateProjectArgs) => {
    const appType = UI_TO_APP_TYPE[args.type]
    const input: Record<string, unknown> = {
      name: args.name,
      php_version: args.phpVersion,
      ssl_enabled: args.ssl,
      app_type: appType,
    }
    if (args.domains?.length) input.extra_domains = args.domains
    if (args.rootPath) input.root_path = args.rootPath
    if (appType === "wordpress") {
      input.wordpress = args.wordpress ?? { install_mode: "wizard" }
    }
    if (appType === "laravel" && args.laravel) input.laravel = args.laravel
    return invoke<RawProject>("create_project", { input }).then(toProject)
  },

  update: (args: UpdateProjectArgs) => {
    const input: Record<string, unknown> = { id: args.id }
    if (args.name !== undefined) input.name = args.name
    if (args.phpVersion !== undefined) input.php_version = args.phpVersion
    if (args.ssl !== undefined) input.ssl_enabled = args.ssl
    if (args.domains !== undefined) input.extra_domains = args.domains
    if (args.node !== undefined) input.node_version = args.node
    return invoke<RawProject>("update_project", { input }).then(toProject)
  },

  checkPhp: (id: string, phpVersion: string) =>
    invoke<RawPhpCompatibility>("check_project_php", { id, phpVersion }).then(
      (r): PhpCompatibility => ({
        phpVersion: r.php_version,
        compatible: r.compatible,
        declared: r.declared,
        resolvedMin: r.resolved_min,
        warning: r.warning,
      }),
    ),

  detectNode: (id: string) =>
    invoke<RawNodeDetection>("detect_project_node", { id }).then(
      (r): NodeDetection => ({
        file: r.file,
        requested: r.requested,
        matched: r.matched,
        nodeVersion: r.node_version,
      }),
    ),

  remove: (id: string) => invoke<unknown>("delete_project", { id }),

  wordpressLoginCapable: () => invoke<string[]>("list_wordpress_login_capable"),

  wordpressLoginUrl: (id: string) => invoke<string>("wordpress_login_url", { id }),
}

export interface ProjectSetupInfo {
  domain: string
  message: string
  adminUsername: string | null
  adminPassword: string | null
}

export interface ProjectWarningInfo {
  domain: string
  message: string
}

interface RawProjectSetup {
  domain: string
  message: string
  admin_username: string | null
  admin_password: string | null
}

interface RawProjectWarning {
  domain: string
  message: string
}

function toProjectSetup(r: RawProjectSetup): ProjectSetupInfo {
  return {
    domain: r.domain,
    message: r.message,
    adminUsername: r.admin_username ?? null,
    adminPassword: r.admin_password ?? null,
  }
}

export interface ProjectEventHandlers {
  created?: (p: Project) => void
  updated?: (p: Project) => void
  deleted?: (id: string) => void
  setup?: (s: ProjectSetupInfo) => void
  warning?: (w: ProjectWarningInfo) => void
  workerChanged?: (w: Worker) => void
}

export async function subscribeProjectEvents(h: ProjectEventHandlers): Promise<UnlistenFn> {
  return subscribeGroup(async (sub) => {
    if (h.created) await sub(listen<RawProject>("project:created", (p) => h.created!(toProject(p))))
    if (h.updated) await sub(listen<RawProject>("project:updated", (p) => h.updated!(toProject(p))))
    if (h.deleted) await sub(listen<{ id: string }>("project:deleted", (p) => h.deleted!(p.id)))
    if (h.setup)
      await sub(listen<RawProjectSetup>("project:setup", (p) => h.setup!(toProjectSetup(p))))
    if (h.workerChanged)
      await sub(listen<RawWorker>("worker:changed", (w) => h.workerChanged!(toWorker(w))))
    if (h.warning)
      await sub(
        listen<RawProjectWarning>("project:warning", (p) =>
          h.warning!({ domain: p.domain, message: p.message }),
        ),
      )
  })
}

interface RawWorker {
  project_id: string
  kind: WorkerKind
  enabled: boolean
  extra_args: string
  state: WorkerState
  pid: number | null
  uptime_secs: number | null
  restarts: number
  last_error: string | null
  command: string
  blocked: string | null
}

export function toWorker(r: RawWorker): Worker {
  return {
    projectId: r.project_id,
    kind: r.kind,
    enabled: r.enabled,
    extraArgs: r.extra_args,
    state: r.state,
    pid: r.pid,
    uptimeSecs: r.uptime_secs,
    restarts: r.restarts,
    lastError: r.last_error,
    command: r.command,
    blocked: r.blocked,
  }
}

export const workers = {
  list: (projectId: string) =>
    invoke<RawWorker[]>("list_workers", { projectId }).then((l) => l.map(toWorker)),
  setEnabled: (projectId: string, kind: WorkerKind, enabled: boolean) =>
    invoke<RawWorker[]>("set_worker_enabled", { projectId, kind, enabled }).then((l) =>
      l.map(toWorker),
    ),
  setArgs: (projectId: string, kind: WorkerKind, extraArgs: string) =>
    invoke<RawWorker>("set_worker_args", { projectId, kind, extraArgs }).then(toWorker),
  start: (projectId: string, kind: WorkerKind) =>
    invoke<RawWorker>("start_worker", { projectId, kind }).then(toWorker),
  stop: (projectId: string, kind: WorkerKind) =>
    invoke<RawWorker>("stop_worker", { projectId, kind }).then(toWorker),
  restart: (projectId: string, kind: WorkerKind) =>
    invoke<RawWorker>("restart_worker", { projectId, kind }).then(toWorker),
  tail: (projectId: string, kind: WorkerKind, lines = 60) =>
    invoke<RawLogLine[]>("tail_worker_log", { projectId, kind, lines }).then((l) =>
      l.map(toLogLine),
    ),
}

export interface AppInstallProgress {
  appType: string
  message: string
  percent: number
}

interface RawAppInstallProgress {
  app_type: string
  message: string
  progress_pct: number
}

function toPercent(pct: number): number {
  if (!Number.isFinite(pct)) return 0
  return Math.min(100, Math.max(0, Math.round(pct)))
}

export function appTypeKey(type: ProjectType): string {
  return UI_TO_APP_TYPE[type]
}

export async function subscribeAppInstallEvents(
  onProgress: (p: AppInstallProgress) => void,
): Promise<UnlistenFn> {
  return listen<RawAppInstallProgress>("app:install", (p) =>
    onProgress({
      appType: p.app_type,
      message: p.message,
      percent: toPercent(p.progress_pct),
    }),
  )
}

export const settings = {
  get: (key: string) => invoke<string | null>("get_setting", { key }),
  set: (key: string, value: string) => invoke<unknown>("set_setting", { key, value }),
}

export const serviceConfig = {
  read: (service: string) => invoke<string>("read_service_config", { service }),
  write: (service: string, content: string) =>
    invoke<unknown>("write_service_config", { service, content }),
}

interface RawInstalledBinary {
  name: string
  version: string
  install_path: string
  installed_at: string
}

function toBundledBinary(r: RawInstalledBinary): BundledBinary {
  return { id: r.name, version: r.version, name: `${r.name} ${r.version}`, meta: r.install_path }
}

export interface AvailableBinary {
  name: string
  version: string
}

interface RawBinarySpec {
  name: string
  version: string
}

export const binaries = {
  installed: () => invoke<RawInstalledBinary[]>("get_binaries").then((v) => v.map(toBundledBinary)),
  available: () =>
    invoke<RawBinarySpec[]>("list_available_binaries").then((v) =>
      v.map((b) => ({ name: b.name, version: b.version })),
    ),
  install: (name: string) => invoke<RawInstalledBinary>("install_binary", { name }),
  remove: (name: string) => invoke<RawInstalledBinary>("remove_binary", { name }).then(toBundledBinary),
}

export interface BinaryDownloadProgress {
  name: string
  percent: number
  downloadedBytes: number
  totalBytes: number
}

export interface BinaryInstalledInfo {
  name: string
  version: string
}

interface RawInstallProgress {
  name: string
  progress_pct: number
  downloaded_bytes?: number
  total_bytes?: number
}

interface RawBinaryInstalled {
  name: string
  version: string
}

export interface BinaryEventHandlers {
  download?: (p: BinaryDownloadProgress) => void
  installed?: (b: BinaryInstalledInfo) => void
  removed?: (b: BinaryInstalledInfo) => void
}

export async function subscribeBinaryEvents(h: BinaryEventHandlers): Promise<UnlistenFn> {
  return subscribeGroup(async (sub) => {
    if (h.download)
      await sub(
        listen<RawInstallProgress>("binary:download", (p) =>
          h.download!({
            name: p.name,
            percent: toPercent(p.progress_pct),
            downloadedBytes: p.downloaded_bytes ?? 0,
            totalBytes: p.total_bytes ?? 0,
          }),
        ),
      )
    if (h.installed)
      await sub(
        listen<RawBinaryInstalled>("binary:installed", (b) =>
          h.installed!({ name: b.name, version: b.version }),
        ),
      )
    if (h.removed)
      await sub(
        listen<RawBinaryInstalled>("binary:removed", (b) =>
          h.removed!({ name: b.name, version: b.version }),
        ),
      )
  })
}

interface RawPhpVersion {
  version: string
  binary_path: string
  is_active: boolean
  installed_at: string
}

export function toPhpVersion(r: RawPhpVersion): PhpVersion {
  return { ver: r.version, state: r.is_active ? "active" : "installed", size: "" }
}

export const php = {
  versions: () => invoke<RawPhpVersion[]>("get_php_versions").then((v) => v.map(toPhpVersion)),
  switch: (version: string, projectId?: string) =>
    invoke<unknown>("switch_php", { version, projectId }),
}

interface RawPhpExtension {
  name: string
  zend: boolean
  enabled: boolean
  loaded: boolean
  locked: string | null
}

function toPhpExtension(r: RawPhpExtension): PhpExtension {
  return { name: r.name, zend: r.zend, on: r.enabled, loaded: r.loaded, locked: r.locked }
}

export const phpExtensions = {
  list: (version: string) =>
    invoke<RawPhpExtension[]>("list_php_extensions", { version }).then((v) =>
      v.map(toPhpExtension),
    ),
  set: (version: string, name: string, enabled: boolean) =>
    invoke<RawPhpExtension[]>("set_php_extension", { version, name, enabled }).then((v) =>
      v.map(toPhpExtension),
    ),
}

export interface PhpEventHandlers {
  switched?: (version: string, projectId: string | null) => void
  extensions?: (version: string, list: PhpExtension[]) => void
}

export async function subscribePhpEvents(h: PhpEventHandlers): Promise<UnlistenFn> {
  return subscribeGroup(async (sub) => {
    if (h.switched)
      await sub(
        listen<{ version: string; project_id: string | null }>("php:switched", (p) =>
          h.switched!(p.version, p.project_id),
        ),
      )
    if (h.extensions)
      await sub(
        listen<{ version: string; extensions: RawPhpExtension[] }>("php:extensions", (p) =>
          h.extensions!(p.version, p.extensions.map(toPhpExtension)),
        ),
      )
  })
}

export const xdebug = {
  get: () => invoke<boolean>("get_xdebug"),
  set: (enabled: boolean) =>
    invoke<{ unavailable_for?: string[] } | null>("set_xdebug", { enabled }).then(
      (info) => info?.unavailable_for ?? [],
    ),
}

export interface XdebugChangedInfo {
  enabled: boolean
  installed: boolean
  unavailableFor: string[]
}

interface RawXdebugChanged {
  enabled: boolean
  installed: boolean
  unavailable_for?: string[]
}

export interface XdebugEventHandlers {
  changed?: (info: XdebugChangedInfo) => void
}

export async function subscribeXdebugEvents(h: XdebugEventHandlers): Promise<UnlistenFn> {
  return subscribeGroup(async (sub) => {
    if (h.changed)
      await sub(
        listen<RawXdebugChanged>("xdebug:changed", (p) =>
          h.changed!({
            enabled: p.enabled,
            installed: p.installed,
            unavailableFor: p.unavailable_for ?? [],
          }),
        ),
      )
  })
}

export const node = {
  versions: () => invoke<RawPhpVersion[]>("node_list").then((v) => v.map(toPhpVersion)),
  use: (version: string, projectId?: string) => invoke<unknown>("node_use", { version, projectId }),
}

interface RawWatcherConfig {
  enabled: boolean
  dir: string | null
  auto_ssl: boolean
}

export const watcher = {
  get: () => invoke<RawWatcherConfig>("get_watcher"),
  set: (c: { enabled: boolean; dir: string | null; autoSsl: boolean }) =>
    invoke<unknown>("set_watcher", {
      config: { enabled: c.enabled, dir: c.dir, auto_ssl: c.autoSsl },
    }),
}

interface RawSystemMetrics {
  cpu: number
  ram_used_mb: number
  ram_total_mb: number
  disk: number
  uptime_secs: number
}

export interface SystemSample {
  metrics: SystemMetrics
  uptime: string
}

function formatUptime(secs: number): string {
  const h = Math.floor(secs / 3600)
  const m = Math.floor((secs % 3600) / 60)
  return h > 0 ? `${h}h ${m}m` : `${m}m`
}

function toSystemSample(r: RawSystemMetrics): SystemSample {
  const gb = (mb: number) => Math.round((mb / 1024) * 10) / 10
  return {
    metrics: {
      cpu: Math.round(r.cpu),
      ramUsed: gb(r.ram_used_mb),
      ramTotal: gb(r.ram_total_mb),
      disk: Math.round(r.disk),
    },
    uptime: formatUptime(r.uptime_secs),
  }
}

export const system = {
  metrics: () => invoke<RawSystemMetrics>("get_system_metrics").then(toSystemSample),
}

export async function subscribeSystemEvents(
  onMetrics: (s: SystemSample) => void,
): Promise<UnlistenFn> {
  return listen<RawSystemMetrics>("system:metrics", (p) => onMetrics(toSystemSample(p)))
}

interface RawSslCert {
  name: string
  host: string
  state: string
  expiry: string
}

function toSslCert(r: RawSslCert): SslCert {
  const state: CertState =
    r.state === "expired" ? "expired" : r.state === "expiring" ? "expiring" : "valid"
  return { name: r.name, host: r.host, state, expiry: r.expiry }
}

interface RawCertDetails {
  issuer: string
  subject: string
  valid_from: string
  valid_to: string
  serial: string
  fingerprint: string
}

function toCertDetails(r: RawCertDetails): CertDetails {
  return {
    issuer: r.issuer,
    subject: r.subject,
    validFrom: r.valid_from,
    validTo: r.valid_to,
    serial: r.serial,
    fingerprint: r.fingerprint,
  }
}

export const ssl = {
  certs: () => invoke<RawSslCert[]>("list_certs").then((v) => v.map(toSslCert)),
  details: (host: string) =>
    invoke<RawCertDetails>("get_cert_details", { host }).then(toCertDetails),
  rootCaTrusted: () => invoke<boolean>("get_root_ca_trusted"),
  trustRootCa: () => invoke<unknown>("trust_root_ca"),
  renew: (domain: string) => invoke<RawSslCert>("renew_cert", { domain }).then(toSslCert),
}

interface RawExternalClient {
  name: string
  display_name: string
  installed: boolean
  install_path: string | null
}

function toDatabaseInfo(name: string): DatabaseInfo {
  return { name }
}

function toDbClient(r: RawExternalClient): DbClient {
  return {
    id: r.name,
    name: r.display_name,
    state: r.installed ? "detected" : "missing",
    progress: 0,
  }
}

export interface DatabaseEventHandlers {
  created?: (name: string, engine: DbEngine) => void
  dropped?: (name: string, engine: DbEngine) => void
}

interface RawDatabaseChanged {
  name: string
  engine?: DbEngine
}

export async function subscribeDatabaseEvents(h: DatabaseEventHandlers): Promise<UnlistenFn> {
  return subscribeGroup(async (sub) => {
    if (h.created)
      await sub(
        listen<RawDatabaseChanged>("database:created", (p) =>
          h.created!(p.name, p.engine ?? "mysql"),
        ),
      )
    if (h.dropped)
      await sub(
        listen<RawDatabaseChanged>("database:dropped", (p) =>
          h.dropped!(p.name, p.engine ?? "mysql"),
        ),
      )
  })
}

export const database = {
  list: (engine: DbEngine) =>
    invoke<string[]>("db_list", { engine }).then((v) => v.map(toDatabaseInfo)),
  create: (name: string, engine: DbEngine) => invoke<unknown>("db_create", { name, engine }),
  drop: (name: string, engine: DbEngine) => invoke<unknown>("db_drop", { name, engine }),
  backupNow: (folder: string, keep: number, engine: DbEngine) =>
    invoke<string>("db_backup_now", { folder, keep, engine }),
  clients: () =>
    invoke<RawExternalClient[]>("list_external_clients").then((v) => v.map(toDbClient)),
  launchClient: (id: string, engine: DbEngine) =>
    invoke<unknown>("launch_external_client", { name: id, engine }),
  installClient: (id: string) => invoke<unknown>("open_external_client_download", { name: id }),
  openUrl: (url: string) => invoke<unknown>("open_url", { url }),
}

export const diagnostics = {
  logDir: () => invoke<string>("get_log_dir"),
  openPath: (path: string) => invoke<unknown>("open_url", { url: path }),
}

interface RawMailAddress {
  Name: string
  Address: string
}
interface RawMailSummary {
  ID: string
  From: RawMailAddress | null
  To: RawMailAddress[] | null
  Subject: string
  Created: string
  Snippet: string
}
interface RawMailList {
  messages: RawMailSummary[] | null
  total: number
}
interface RawMailDetail {
  HTML: string
  Text: string
  Attachments?: { FileName: string; ContentType: string; Size: number }[]
}

function fmtAddr(a: RawMailAddress | null | undefined): string {
  if (!a || !a.Address) return ""
  return a.Name ? `${a.Name} <${a.Address}>` : a.Address
}

function fmtAddrList(list: RawMailAddress[] | null | undefined): string {
  if (!list || list.length === 0) return ""
  return list.map(fmtAddr).filter(Boolean).join(", ")
}

function fmtMailTime(iso: string): string {
  const d = new Date(iso)
  if (Number.isNaN(d.getTime())) return iso
  return d.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" })
}

export function toMailSummary(r: RawMailSummary): MailMessage {
  return {
    id: r.ID,
    from: fmtAddr(r.From),
    to: fmtAddrList(r.To),
    subject: r.Subject || "(no subject)",
    time: fmtMailTime(r.Created),
    snippet: r.Snippet,
  }
}

export interface MailReceivedInfo {
  id: string
  subject: string
  from: string
  to: string[]
}

interface RawMailReceived {
  id: string
  subject: string
  from: string
  to?: string[]
}

export interface MailEventHandlers {
  received?: (m: MailReceivedInfo) => void
}

export async function subscribeMailEvents(h: MailEventHandlers): Promise<UnlistenFn> {
  return subscribeGroup(async (sub) => {
    if (h.received)
      await sub(
        listen<RawMailReceived>("mail:received", (m) =>
          h.received!({ id: m.id, subject: m.subject, from: m.from, to: m.to ?? [] }),
        ),
      )
  })
}

export const mail = {
  list: () =>
    invoke<RawMailList>("mailpit_messages").then((r) => (r.messages ?? []).map(toMailSummary)),
  detail: (id: string) =>
    invoke<RawMailDetail>("mailpit_message", { id }).then((d) => ({
      html: d.HTML,
      text: d.Text,
      attachments: (d.Attachments ?? []).map((a) => ({
        name: a.FileName || "(unnamed)",
        type: a.ContentType,
        size: a.Size,
      })),
    })),
  raw: (id: string) => invoke<string>("mailpit_message_raw", { id }),
  remove: (id: string) => invoke<unknown>("mailpit_delete", { id }),
  clearAll: () => invoke<unknown>("mailpit_clear_all"),
}

interface RawDiagnosis {
  code: string
  severity: string
  title: string
  detail: string
  remedy: string | null
}

function toSeverity(s: string): Severity {
  switch (s.trim().toLowerCase()) {
    case "ok":
      return "ok"
    case "fail":
      return "fail"
    default:
      return "warn"
  }
}

export function toDiagnosis(r: RawDiagnosis): Diagnosis {
  return {
    code: r.code,
    severity: toSeverity(r.severity),
    title: r.title,
    detail: r.detail,
    remedy: r.remedy ?? null,
  }
}

export const doctor = {
  run: () => invoke<RawDiagnosis[]>("doctor").then((v) => v.map(toDiagnosis)),
}

interface RawJobStarted {
  job_id: string
}

interface RawJobProgress {
  job_id: string
  state: string
  phase: string
  log: string[]
  next_cursor: number
  error: string | null
}

function toJobState(s: string): JobState {
  switch (s.trim().toLowerCase()) {
    case "succeeded":
      return "succeeded"
    case "failed":
      return "failed"
    case "cancelled":
      return "cancelled"
    default:
      return "running"
  }
}

function toJobProgress(r: RawJobProgress): JobProgress {
  return {
    jobId: r.job_id,
    state: toJobState(r.state),
    phase: r.phase,
    log: r.log,
    nextCursor: r.next_cursor,
    error: r.error ?? null,
  }
}

export const jobs = {
  installBinary: (name: string) =>
    invoke<RawJobStarted>("install_binary_job", { name }).then((r) => r.job_id),
  reinstallBinary: (name: string) =>
    invoke<RawJobStarted>("reinstall_binary_job", { name }).then((r) => r.job_id),
  installPhp: (version: string) =>
    invoke<RawJobStarted>("install_php_job", { version }).then((r) => r.job_id),
  setXdebug: (enabled: boolean) =>
    invoke<RawJobStarted>("set_xdebug_job", { enabled }).then((r) => r.job_id),
  status: (jobId: string, cursor: number) =>
    invoke<RawJobProgress>("job_status", { jobId, cursor }).then(toJobProgress),
  cancel: (jobId: string) => invoke<unknown>("job_cancel", { jobId }),
}

export type DumpCategory =
  | "dump"
  | "query"
  | "job"
  | "view"
  | "request"
  | "log"
  | "cache"
  | "http"

export interface DumpEvent {
  id: number
  category: DumpCategory
  tsMs: number
  site: string
  requestId: string
  payload: unknown
}

export interface DumpsPage {
  events: DumpEvent[]
  removedIds: number[]
  counts: Record<string, number>
  latestId: number
  minLiveId: number
}

export interface DumpsInfo {
  enabled: boolean
  listening: boolean
  endpoint: string
  scriptPath: string
  phpRunning: boolean
}

interface RawDumpEvent {
  id: number
  category: string
  ts_ms: number
  site: string
  request_id: string
  payload: unknown
}

interface RawDumpsPage {
  events: RawDumpEvent[]
  removed_ids: number[]
  counts: Record<string, number>
  latest_id: number
  min_live_id: number
}

interface RawDumpsInfo {
  enabled: boolean
  listening: boolean
  endpoint: string
  script_path: string
  php_running: boolean
}

const DUMP_CATEGORIES: readonly DumpCategory[] = [
  "dump",
  "query",
  "job",
  "view",
  "request",
  "log",
  "cache",
  "http",
]

function toDumpCategory(value: string): DumpCategory {
  const found = DUMP_CATEGORIES.find((c) => c === value)
  return found ?? "log"
}

function toDumpEvent(r: RawDumpEvent): DumpEvent {
  return {
    id: r.id,
    category: toDumpCategory(r.category),
    tsMs: r.ts_ms,
    site: r.site,
    requestId: r.request_id,
    payload: r.payload,
  }
}

function toDumpsPage(r: RawDumpsPage): DumpsPage {
  return {
    events: r.events.map(toDumpEvent),
    removedIds: r.removed_ids,
    counts: r.counts,
    latestId: r.latest_id,
    minLiveId: r.min_live_id,
  }
}

function toDumpsInfo(r: RawDumpsInfo): DumpsInfo {
  return {
    enabled: r.enabled,
    listening: r.listening,
    endpoint: r.endpoint,
    scriptPath: r.script_path,
    phpRunning: r.php_running,
  }
}

export const dumps = {
  list: (sinceId: number) =>
    invoke<RawDumpsPage>("list_dumps", { sinceId }).then(toDumpsPage),
  clear: () => invoke<unknown>("clear_dumps"),
  status: () => invoke<RawDumpsInfo>("dumps_status").then(toDumpsInfo),
  setCapture: (enabled: boolean) =>
    invoke<RawDumpsInfo>("set_dump_capture", { enabled }).then(toDumpsInfo),
}

export interface TrayCommandHandlers {
  startAll: () => void
  openProjects: () => void
}

export async function subscribeTrayCommands(h: TrayCommandHandlers): Promise<UnlistenFn> {
  return subscribeGroup(async (sub) => {
    await sub(listen<null>("tray:start-all", () => h.startAll()))
    await sub(listen<null>("tray:open-projects", () => h.openProjects()))
  })
}

export type TunnelProvider = "cloudflare" | "ngrok"

export interface Tunnel {
  projectId: string
  domain: string
  provider: TunnelProvider
  url: string | null
  running: boolean
  startedAt: string
}

export interface TunnelOverview {
  tunnels: Tunnel[]
  cloudflaredInstalled: boolean
  ngrokInstalled: boolean
  ngrokTokenSaved: boolean
}

interface RawTunnel {
  project_id: string
  domain: string
  provider: TunnelProvider
  url: string | null
  running: boolean
  pid: number | null
  started_at: string
}

interface RawTunnelOverview {
  tunnels: RawTunnel[]
  cloudflared_installed: boolean
  ngrok_installed: boolean
  ngrok_token_saved: boolean
}

function toTunnel(r: RawTunnel): Tunnel {
  return {
    projectId: r.project_id,
    domain: r.domain,
    provider: r.provider,
    url: r.url,
    running: r.running,
    startedAt: r.started_at,
  }
}

function toTunnelOverview(r: RawTunnelOverview): TunnelOverview {
  return {
    tunnels: r.tunnels.map(toTunnel),
    cloudflaredInstalled: r.cloudflared_installed,
    ngrokInstalled: r.ngrok_installed,
    ngrokTokenSaved: r.ngrok_token_saved,
  }
}

export const tunnels = {
  list: () => invoke<RawTunnelOverview>("list_tunnels").then(toTunnelOverview),
  start: (projectId: string, provider: TunnelProvider) =>
    invoke<RawTunnel>("start_tunnel", { projectId, provider }).then(toTunnel),
  stop: (projectId: string) => invoke<RawTunnel | null>("stop_tunnel", { projectId }),
  setNgrokToken: (token: string) =>
    invoke<RawTunnelOverview>("set_ngrok_token", { token }).then(toTunnelOverview),
}

export interface TunnelEventHandlers {
  started?: (t: Tunnel) => void
  stopped?: (projectId: string, reason: string | null) => void
  providers?: (o: TunnelOverview) => void
}

export async function subscribeTunnelEvents(h: TunnelEventHandlers): Promise<UnlistenFn> {
  return subscribeGroup(async (sub) => {
    if (h.started) await sub(listen<RawTunnel>("tunnel:started", (t) => h.started!(toTunnel(t))))
    if (h.stopped)
      await sub(
        listen<{ project_id: string; reason?: string | null }>("tunnel:stopped", (p) =>
          h.stopped!(p.project_id, p.reason ?? null),
        ),
      )
    if (h.providers)
      await sub(listen<RawTunnelOverview>("tunnel:providers", (o) => h.providers!(toTunnelOverview(o))))
  })
}
