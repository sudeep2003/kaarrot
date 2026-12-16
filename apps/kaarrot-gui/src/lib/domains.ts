export const TLD = "test"

const MAX_NAME_BYTES = 253
const MAX_LABEL_BYTES = 63

export function normalizeDomain(raw: string): { fqdn: string } | { error: string } {
  const trimmed = raw.trim().replace(/\.+$/, "")
  if (trimmed === "") return { error: "Enter a domain" }

  const lowered = trimmed.toLowerCase()
  const suffix = `.${TLD}`
  const sub = lowered.endsWith(suffix) ? lowered.slice(0, -suffix.length) : lowered

  if (sub === "") return { error: `\`${TLD}\` on its own is not a site name` }
  // eslint-disable-next-line no-control-regex
  if (/[^\x00-\x7F]/.test(sub)) return { error: "Only ASCII letters, digits and hyphens" }
  if (sub.length > MAX_NAME_BYTES) return { error: "That name is too long" }

  const labels = sub.split(".")
  for (let i = 0; i < labels.length; i++) {
    const label = labels[i] ?? ""
    if (label === "") return { error: "A name cannot have an empty part" }
    if (label.includes("*")) {
      if (label !== "*") return { error: "A wildcard must be a whole part: *.example" }
      if (i !== 0) return { error: "A wildcard must be the leftmost part" }
      if (labels.length === 1) return { error: "A bare * is not a domain" }
      continue
    }
    if (label.length > MAX_LABEL_BYTES) return { error: "One part of that name is too long" }
    if (!/^[a-z0-9-]+$/.test(label)) return { error: "Only letters, digits and hyphens" }
    if (label.startsWith("-") || label.endsWith("-")) {
      return { error: "A part cannot start or end with a hyphen" }
    }
  }

  return { fqdn: `${sub}.${TLD}` }
}

export function isWildcard(fqdn: string): boolean {
  return fqdn.startsWith("*.")
}
