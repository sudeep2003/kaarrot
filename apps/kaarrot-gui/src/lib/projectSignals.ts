import { toast } from "sonner"
import type { ProjectSetupInfo, ProjectWarningInfo } from "@/lib/ipc"

const SETTLE_GRACE_MS = 600

type Signal =
  | { kind: "warning"; value: ProjectWarningInfo }
  | { kind: "setup"; value: ProjectSetupInfo }

interface FlowState {
  domain: string | null
}

const openFlows = new Set<FlowState>()
let buffered: Signal[] = []

function release(signal: Signal): void {
  if (signal.kind === "warning") {
    toast.warning(`${signal.value.domain}: ${signal.value.message}`)
  } else {
    toast.info(signal.value.message)
  }
}

function accept(signal: Signal): void {
  if (openFlows.size === 0) {
    release(signal)
    return
  }
  buffered.push(signal)
}

export function deliverProjectWarning(warning: ProjectWarningInfo): void {
  accept({ kind: "warning", value: warning })
}

export function deliverProjectSetup(setup: ProjectSetupInfo): void {
  accept({ kind: "setup", value: setup })
}

export interface ProjectFlowResult {
  warnings: ProjectWarningInfo[]
  setup: ProjectSetupInfo | null
}

export interface ProjectFlow {
  identify: (domain: string) => void
  settle: () => Promise<ProjectFlowResult>
  release: () => void
}

export function openProjectFlow(domain: string | null): ProjectFlow {
  const flow: FlowState = { domain }
  openFlows.add(flow)
  let closed = false

  const closeAndDrain = (claim: boolean): ProjectFlowResult => {
    openFlows.delete(flow)
    const result: ProjectFlowResult = { warnings: [], setup: null }
    const mine = flow.domain
    if (claim && mine !== null) {
      const kept: Signal[] = []
      for (const signal of buffered) {
        if (signal.value.domain !== mine) {
          kept.push(signal)
        } else if (signal.kind === "warning") {
          result.warnings.push(signal.value)
        } else {
          result.setup = signal.value
        }
      }
      buffered = kept
    }
    if (openFlows.size === 0) {
      const orphans = buffered
      buffered = []
      for (const signal of orphans) release(signal)
    }
    return result
  }

  return {
    identify: (d) => {
      flow.domain = d
    },
    settle: async () => {
      if (closed) return { warnings: [], setup: null }
      await new Promise<void>((resolve) => {
        setTimeout(() => resolve(), SETTLE_GRACE_MS)
      })
      if (closed) return { warnings: [], setup: null }
      closed = true
      return closeAndDrain(true)
    },
    release: () => {
      if (closed) return
      closed = true
      closeAndDrain(false)
    },
  }
}
