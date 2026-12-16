import { toast } from "sonner"
import { useServices } from "@/store/services"
import type { ServiceFailure } from "@/lib/ipc"
import type { ServiceStatus } from "@/lib/types"

export function stackIsRunning(services: ServiceStatus[]): boolean {
  return services.some((s) => s.status === "running" && s.id !== "mailpit")
}

export interface PortMove {
  name: string
  from: number
  to: number
}

export function movedDatabasePorts(before: ServiceStatus[], after: ServiceStatus[]): PortMove[] {
  return after.flatMap((now) => {
    if (now.id !== "mariadb" && now.id !== "postgres") return []
    const was = before.find((s) => s.id === now.id)
    if (!was?.port || !now.port || was.port === now.port) return []
    return [{ name: now.name, from: was.port, to: now.port }]
  })
}

function reportMovedPorts(before: ServiceStatus[]): void {
  for (const m of movedDatabasePorts(before, useServices.getState().services)) {
    toast.info(
      `${m.name} is on port ${m.to}: another program already uses ${m.from}. ` +
        `Kaarrot keeps ${m.name} on ${m.to} — use DB_PORT=${m.to} in a project's .env.`,
    )
  }
}

function nameList(services: ServiceStatus[]): string {
  const names = services.map((s) => s.name)
  if (names.length <= 1) return names[0] ?? ""
  return `${names.slice(0, -1).join(", ")} and ${names[names.length - 1]}`
}

function displayName(services: ServiceStatus[], id: string): string {
  return services.find((s) => s.id === id)?.name ?? id
}

function explainFailures(
  services: ServiceStatus[],
  errors: ServiceFailure[],
  stuck: ServiceStatus[],
  verb: string,
): string {
  const reasons = errors.map((e) => `${displayName(services, e.name)}: ${e.message}`)
  const unexplained = stuck.filter((s) => !errors.some((e) => e.name === s.id))
  if (unexplained.length > 0) {
    reasons.push(
      `${nameList(unexplained)} did not ${verb} and the daemon gave no reason — ` +
        `open Services and read that service's log.`,
    )
  }
  return reasons.join(" · ")
}

export async function startAllServices(): Promise<void> {
  const pending = toast.loading("Starting services…")
  const before = useServices.getState().services
  try {
    const { services, errors, attempted } = await useServices.getState().startAll()
    reportMovedPorts(before)
    const started = services.filter((s) => attempted.includes(s.id))
    const idle = started.filter((s) => s.status !== "running")
    if (idle.length === 0 && errors.length === 0) {
      toast.success(`All ${started.length} services are running`, { id: pending })
      return
    }
    const why = explainFailures(services, errors, idle, "start")
    toast.warning(
      idle.length === 0
        ? `All ${started.length} services are running, but Kaarrot reported: ${why}`
        : `${started.length - idle.length} of ${started.length} services are running. ${why}`,
      { id: pending },
    )
  } catch (e) {
    toast.error(
      `Kaarrot couldn't start the services: ${String(e)} — check that kaarrotd is running, then try again.`,
      { id: pending },
    )
  }
}

export async function stopAllServices(): Promise<void> {
  const pending = toast.loading("Stopping services…")
  try {
    const { services, errors } = await useServices.getState().stopAll()
    const up = services.filter((s) => s.status === "running")
    if (up.length === 0 && errors.length === 0) {
      toast.success("All services stopped", { id: pending })
      return
    }
    const why = explainFailures(services, errors, up, "stop")
    toast.warning(
      up.length === 0
        ? `All services stopped, but Kaarrot reported: ${why}`
        : `${nameList(up)} ${up.length === 1 ? "is" : "are"} still running. ${why}`,
      { id: pending },
    )
  } catch (e) {
    toast.error(
      `Kaarrot couldn't stop the services: ${String(e)} — check that kaarrotd is running, then try again.`,
      { id: pending },
    )
  }
}

export async function toggleService(id: string): Promise<void> {
  const svc = useServices.getState().services.find((s) => s.id === id)
  const label = svc?.name ?? id
  const wasRunning = svc?.status === "running"
  const before = useServices.getState().services
  try {
    await useServices.getState().toggle(id)
    reportMovedPorts(before)
  } catch (e) {
    toast.error(
      wasRunning
        ? `Couldn't stop ${label}: ${String(e)} — it may be mid-request; try again in a moment.`
        : `Couldn't start ${label}: ${String(e)} — check its log in Services for the reason, and that its port is free.`,
    )
  }
}

export async function restartService(id: string): Promise<void> {
  const before = useServices.getState().services
  const label = before.find((s) => s.id === id)?.name ?? id
  try {
    await useServices.getState().restart(id)
    reportMovedPorts(before)
  } catch (e) {
    toast.error(
      `Couldn't restart ${label}: ${String(e)} — check its log in Services, then try again.`,
    )
  }
}
