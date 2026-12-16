import { jobs } from "@/lib/ipc"
import type { JobProgress } from "@/lib/types"

const POLL_INTERVAL_MS = 400

function sleep(ms: number): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, ms))
}

export interface RunJobOptions {
  onStarted?: (jobId: string) => void
  onProgress?: (progress: JobProgress) => void
  signal?: AbortSignal
}

export async function runJob(
  start: () => Promise<string>,
  options: RunJobOptions = {},
): Promise<JobProgress> {
  const { onStarted, onProgress, signal } = options

  const jobId = await start()
  onStarted?.(jobId)

  let cursor = 0
  let cancelRequested = false

  const requestCancel = async () => {
    if (cancelRequested) return
    cancelRequested = true
    try {
      await jobs.cancel(jobId)
    } catch { /* nothing to do */ }
  }

  const onAbort = () => void requestCancel()
  signal?.addEventListener("abort", onAbort, { once: true })

  try {
    if (signal?.aborted) await requestCancel()

    for (;;) {
      const progress = await jobs.status(jobId, cursor)
      cursor = progress.nextCursor
      onProgress?.(progress)

      if (progress.state !== "running") return progress

      await sleep(POLL_INTERVAL_MS)
      if (signal?.aborted) await requestCancel()
    }
  } finally {
    signal?.removeEventListener("abort", onAbort)
  }
}

export function appendLog(previous: string[], incoming: string[], limit = 300): string[] {
  if (incoming.length === 0) return previous
  const next = previous.concat(incoming)
  return next.length > limit ? next.slice(next.length - limit) : next
}
