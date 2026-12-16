export type Theme = "dark" | "light"

export type ViewId =
  | "overview"
  | "services"
  | "projects"
  | "php"
  | "node"
  | "database"
  | "ssl"
  | "mail"
  | "watcher"
  | "debug"
  | "tooling"
  | "logs"
  | "doctor"
  | "settings"

export type WebServer = "Apache" | "Nginx"
export type ProjectType = "Plain PHP" | "Laravel" | "WordPress" | "Symfony" | "CakePHP" | "Drupal"

export type LaravelStarterKit = "none" | "react" | "vue" | "livewire" | "svelte"
export type LaravelAuthProvider = "laravel" | "work_os"
export type LaravelTesting = "pest" | "php_unit"
export type LaravelDatabase = "sqlite" | "mysql" | "mariadb" | "pgsql" | "sqlsrv"
export type LaravelJsRuntime = "npm" | "bun" | "skip"

export interface LaravelSetupOptions {
  starter_kit: LaravelStarterKit
  auth: LaravelAuthProvider
  livewire_class_components: boolean
  teams: boolean
  testing: LaravelTesting
  database: LaravelDatabase
  js: LaravelJsRuntime
  git: boolean
  boost: boolean
}

export interface WordPressSetupOptions {
  install_mode: "wizard" | "wpcli"
  site_title?: string
  admin_user?: string
  admin_password?: string
  admin_email?: string
  blog_public?: boolean
  locale?: string
  core_version?: string
  pretty_permalinks?: boolean
}

export type ServiceRunState = "running" | "starting" | "stopped"

export interface ServiceStatus {
  id: string
  name: string
  port: number
  status: ServiceRunState
  cpu: number
  mem: number
  uptime: number
  auto: boolean
  installed: boolean
  hint?: string
  conflict?: boolean
  size?: string
  dl?: number
}

export interface Project {
  id: string
  name: string
  url: string
  domains: string[]
  path: string
  phpVer: string
  node?: string
  server: WebServer
  root: string
  type?: ProjectType
  db?: string
  dbEngine?: DbEngine
  ssl: boolean
  sslExp?: string
}

export type WorkerKind = "queue" | "schedule" | "horizon"

export const WORKER_KINDS: readonly WorkerKind[] = ["queue", "schedule", "horizon"]

export type WorkerState = "stopped" | "starting" | "running" | "backing_off" | "failed"

export interface Worker {
  projectId: string
  kind: WorkerKind
  enabled: boolean
  extraArgs: string
  state: WorkerState
  pid: number | null
  uptimeSecs: number | null
  restarts: number
  lastError: string | null
  command: string
  blocked: string | null
}

export interface ProjectSettings {
  siteName: string
  domain: string
  folder: string
  docRoot: string
  appType: ProjectType
  php: string
  node: string
  server: WebServer
  database: string
  ssl: boolean
  urls: string[]
  rewrites: string[]
}

export type VersionState = "active" | "installed" | "available" | "installing"

export interface PhpVersion {
  ver: string
  state: VersionState
  size: string
  prog?: number
}
export type NodeVersion = PhpVersion

export interface PhpCompatibility {
  phpVersion: string
  compatible: boolean
  declared: string | null
  resolvedMin: string | null
  warning: string | null
}

export interface PhpExtension {
  name: string
  zend: boolean
  on: boolean
  loaded: boolean
  locked: string | null
}
export interface IniSetting {
  key: string
  value: string
  description?: string
}

export type DbEngine = "mysql" | "mariadb" | "postgres"

export interface DatabaseInfo {
  name: string
}
export interface DbClient {
  id: string
  name: string
  state: "detected" | "missing"
  version?: string
  progress: number
}
export interface BackupConfig {
  enabled: boolean
  frequency: "Hourly" | "Daily" | "Weekly"
  time: string
  keep: number
  path: string
  lastRun?: string
  progress: number
}
export interface MysqlConfig {
  host: string
  port: string
  user: string
  pass: string
}
export interface ProjectCred {
  name: string
  meta: string
}

export type CertState = "valid" | "expiring" | "expired"
export interface SslCert {
  name: string
  host: string
  state: CertState
  expiry: string
}
export interface CertDetails {
  issuer: string
  subject: string
  validFrom: string
  validTo: string
  serial: string
  fingerprint: string
}

export interface MailMessage {
  id: string
  from: string
  to: string
  subject: string
  time: string
  snippet?: string
  html?: string
  text?: string
  raw?: string
  headers?: string
  attachments?: MailAttachment[]
}

export interface MailAttachment {
  name: string
  type: string
  size: number
}

export interface WatcherEvent {
  time: string
  msg: string
  kind: "ok" | "scan" | "off"
}
export interface WatcherConfig {
  enabled: boolean
  dir: string
  autoSsl: boolean
  notify: boolean
  events: WatcherEvent[]
}

export type DebugTab = "dumps" | "queries" | "table" | "mail" | "tinker"
export interface DebugDump {
  type: string
  file: string
  time: string
  payload: string
}
export interface DebugQuery {
  sql: string
  count: number
  ms: number
  slow: boolean
}
export interface TinkerLine {
  time: string
  text: string
  kind: "in" | "out" | "err"
}
export interface XdebugConfig {
  enabled: boolean
  modes: { debug: boolean; develop: boolean; profile: boolean; trace: boolean }
  port: string
  ide: string
}

export interface ToolGroup {
  name: string
  version: string
  commands: string[]
}
export type TunnelProvider = "ngrok" | "cloudflare" | "expose"
export interface Tunnel {
  provider: TunnelProvider
  status: "idle" | "active" | "error"
  label: string
  url?: string
}
export interface BundledBinary {
  id: string
  version: string
  name: string
  meta: string
}

export type LogLevel = "DEBUG" | "INFO" | "NOTICE" | "WARN" | "ERROR"

export const LOG_LEVELS = ["DEBUG", "INFO", "NOTICE", "WARN", "ERROR"] as const

export function levelRank(level: LogLevel): number {
  return LOG_LEVELS.indexOf(level)
}

export interface LogLine {
  time: string
  svc: string
  level: LogLevel
  msg: string
}

export interface SystemMetrics {
  cpu: number
  ramUsed: number
  ramTotal: number
  disk: number
}
export interface Alert {
  id: string
  text: string
  btn: string
  severity: "warn" | "error" | "info"
  action: ViewId
}

export interface AppSettings {
  theme: Theme
  bootOnStartup: boolean
  notifications: boolean
  autoUpdate: boolean
  crashGuard: boolean
}

export interface WizardDownload {
  name: string
  status: "queued" | "downloading" | "verifying" | "done" | "failed"
  progress: number
}

export type Severity = "ok" | "warn" | "fail"

export interface Diagnosis {
  code: string
  severity: Severity
  title: string
  detail: string
  remedy: string | null
}

export const SEVERITIES = ["fail", "warn", "ok"] as const

export type JobState = "running" | "succeeded" | "failed" | "cancelled"

export interface JobProgress {
  jobId: string
  state: JobState
  phase: string
  log: string[]
  nextCursor: number
  error: string | null
}
