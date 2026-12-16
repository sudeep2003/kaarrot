import type { Diagnosis, Severity, ViewId } from "@/lib/types"

const SEVERITY_RANK: Record<Severity, number> = { fail: 0, warn: 1, ok: 2 }

export function severityRank(severity: Severity): number {
  return SEVERITY_RANK[severity]
}

export function groupBySeverity(findings: Diagnosis[]): Record<Severity, Diagnosis[]> {
  const groups: Record<Severity, Diagnosis[]> = { fail: [], warn: [], ok: [] }
  for (const f of findings) groups[f.severity].push(f)
  return groups
}

export interface RemedyCommand {
  text: string
  template: boolean
}

export function remedyCommand(remedy: string | null): RemedyCommand | null {
  if (!remedy) return null

  const backticked = /`(kaarrot [^`]+)`/.exec(remedy)
  const raw = backticked?.[1] ?? (remedy.trimStart().startsWith("kaarrot ") ? remedy : null)
  if (!raw) return null

  const text = raw.trim().split(/\s{2,}/)[0]?.trim()
  if (!text) return null

  return { text, template: /[<>]/.test(text) }
}

export type RemedyAction =
  | { kind: "restartService"; label: string; service: string }
  | { kind: "installBinary"; label: string; name: string }
  | { kind: "reinstallBinary"; label: string; name: string }
  | { kind: "navigate"; label: string; view: ViewId }
  | { kind: "openInstaller"; label: string }
  | { kind: "newProject"; label: string }

const SERVICE_LABEL: Record<string, string> = {
  apache: "Apache",
  nginx: "Nginx",
  mysql: "MySQL",
  mariadb: "MariaDB",
  postgres: "PostgreSQL",
  redis: "Redis",
  mailpit: "Mailpit",
  php: "PHP",
}

export function serviceLabel(id: string): string {
  return SERVICE_LABEL[id] ?? id
}

function binaryLabel(name: string): string {
  const php = /^php-(.+)$/.exec(name)
  return php?.[1] ? `PHP ${php[1]}` : name
}

const RESTART = /^kaarrot restart ([a-z0-9][a-z0-9._-]*)$/
const INSTALL = /^kaarrot binary install ([a-z0-9][a-z0-9._+-]*)$/
const REINSTALL = /^kaarrot binary reinstall ([a-z0-9][a-z0-9._+-]*)$/

export function remedyAction(finding: Diagnosis): RemedyAction | null {
  const { code, remedy } = finding

  if (code === "no_php_installed") {
    return { kind: "openInstaller", label: "Install PHP" }
  }
  if (code === "no_sites") {
    return { kind: "newProject", label: "Create a site" }
  }

  if (!remedy) return null

  if (/Kaarrot ▸ SSL/.test(remedy) && !/certutil/i.test(remedy)) {
    return { kind: "navigate", label: "Open SSL", view: "ssl" }
  }

  const command = remedyCommand(remedy)
  if (!command || command.template) return null

  const restart = RESTART.exec(command.text)
  if (restart?.[1]) {
    return {
      kind: "restartService",
      label: `Restart ${serviceLabel(restart[1])}`,
      service: restart[1],
    }
  }

  const install = INSTALL.exec(command.text)
  if (install?.[1]) {
    return { kind: "installBinary", label: `Install ${binaryLabel(install[1])}`, name: install[1] }
  }

  const reinstall = REINSTALL.exec(command.text)
  if (reinstall?.[1]) {
    return {
      kind: "reinstallBinary",
      label: `Update ${binaryLabel(reinstall[1])}`,
      name: reinstall[1],
    }
  }

  return null
}
