import type { AvailableBinary } from "@/lib/ipc"
import type { BundledBinary } from "@/lib/types"

export function installedIds(binaries: BundledBinary[]): Set<string> {
  return new Set(binaries.map((b) => b.id))
}

export const OPT_IN = new Set(["cloudflared", "ngrok", "mariadb", "postgres"])

function versioned(name: string): { family: string; version: number[] } | null {
  const m = /^(.+)-(\d+(?:\.\d+)*)$/.exec(name)
  return m ? { family: m[1], version: m[2].split(".").map(Number) } : null
}

const newer = (a: number[], b: number[]): boolean => {
  for (let i = 0; i < Math.max(a.length, b.length); i++) {
    if ((a[i] ?? 0) !== (b[i] ?? 0)) return (a[i] ?? 0) > (b[i] ?? 0)
  }
  return false
}

export function defaultSelection(
  catalogue: AvailableBinary[],
  installed: Set<string>,
): Record<string, boolean> {
  const newest = new Map<string, number[]>()
  const present = new Set<string>()
  for (const b of catalogue) {
    const v = versioned(b.name)
    if (!v) continue
    if (installed.has(b.name)) present.add(v.family)
    const best = newest.get(v.family)
    if (!best || newer(v.version, best)) newest.set(v.family, v.version)
  }
  return Object.fromEntries(
    catalogue.map((b) => {
      const v = versioned(b.name)
      const wanted = !v || (!present.has(v.family) && !newer(newest.get(v.family) ?? [], v.version))
      return [b.name, wanted && !installed.has(b.name) && !OPT_IN.has(b.name)]
    }),
  )
}

export const WIZARD_OFFERED_KEY = "kaarrot.setupWizardOffered"

export interface InstalledState {
  hydrated: boolean
  binaries: BundledBinary[]
  binariesLoading: boolean
  binariesError: string | null
}

export function shouldOfferWizard(state: InstalledState, alreadyOffered: boolean): boolean {
  return (
    state.hydrated &&
    !state.binariesLoading &&
    state.binariesError === null &&
    state.binaries.length === 0 &&
    !alreadyOffered
  )
}
