import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select"
import { useNode } from "@/store/node"
import { cn } from "@/lib/utils"

const GLOBAL = "global"

export function NodeVersionSelect({
  value,
  onChange,
  label,
  disabled,
  className,
}: {
  value: string | undefined
  onChange: (version: string | undefined) => void
  label: string
  disabled?: boolean
  className?: string
}) {
  const versions = useNode((s) => s.versions)
  const active = useNode((s) => s.active)
  const loading = useNode((s) => s.loading)

  if (loading) {
    return (
      <span aria-busy className={cn("text-[11.5px] text-muted-foreground", className)}>
        Reading versions…
      </span>
    )
  }

  if (versions.length === 0 && value === undefined) {
    return (
      <span className={cn("text-[11.5px] text-muted-foreground", className)}>
        No Node.js installed
      </span>
    )
  }

  const options = versions.map((v) => ({ ver: v.ver, installed: true }))
  if (value !== undefined && !options.some((o) => o.ver === value)) {
    options.unshift({ ver: value, installed: false })
  }

  return (
    <Select
      value={value ?? GLOBAL}
      onValueChange={(v) => onChange(v === GLOBAL || v == null ? undefined : String(v))}
      disabled={disabled}
    >
      <SelectTrigger aria-label={label} className={cn("font-mono", className)}>
        <SelectValue placeholder="Choose a version" />
      </SelectTrigger>
      <SelectContent>
        <SelectItem value={GLOBAL}>
          {active ? `Global (${active})` : "Global"}
        </SelectItem>
        {options.map((o) => (
          <SelectItem key={o.ver} value={o.ver}>
            {o.installed ? o.ver : `${o.ver} — not installed`}
          </SelectItem>
        ))}
      </SelectContent>
    </Select>
  )
}
