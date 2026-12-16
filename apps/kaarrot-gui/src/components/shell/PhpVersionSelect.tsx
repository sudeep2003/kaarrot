import { Button } from "@/components/ui/button"
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select"
import { usePhp } from "@/store/php"
import { useUI } from "@/store/ui"
import { cn } from "@/lib/utils"

export function PhpVersionSelect({
  value,
  onChange,
  size = "default",
  label,
  className,
}: {
  value: string
  onChange: (version: string) => void
  size?: "sm" | "default"
  label: string
  className?: string
}) {
  const versions = usePhp((s) => s.versions)
  const loading = usePhp((s) => s.loading)
  const setFirstRunOpen = useUI((s) => s.setFirstRunOpen)

  if (loading) {
    return (
      <span
        aria-busy
        className={cn(
          "text-[11.5px] whitespace-nowrap text-muted-foreground",
          className,
        )}
      >
        Reading versions…
      </span>
    )
  }

  if (versions.length === 0) {
    return (
      <span className={cn("flex items-center gap-2", className)}>
        <span className="text-[11.5px] whitespace-nowrap text-muted-foreground">
          No PHP installed
        </span>
        <Button variant="secondary" size="sm" onClick={() => setFirstRunOpen(true)}>
          Install PHP
        </Button>
      </span>
    )
  }

  if (versions.length === 1 && versions[0].ver === value) {
    return (
      <span
        title="The only PHP version installed"
        className={cn(
          "font-mono text-[11.5px] whitespace-nowrap text-muted-foreground",
          className,
        )}
      >
        PHP {versions[0].ver}
      </span>
    )
  }

  const options = versions.some((v) => v.ver === value)
    ? versions.map((v) => ({ ver: v.ver, installed: true }))
    : [
        ...(value ? [{ ver: value, installed: false }] : []),
        ...versions.map((v) => ({ ver: v.ver, installed: true })),
      ]

  return (
    <Select value={value} onValueChange={(v) => v && onChange(String(v))}>
      <SelectTrigger size={size} aria-label={label} className={cn("font-mono", className)}>
        <SelectValue placeholder="Choose a version" />
      </SelectTrigger>
      <SelectContent>
        {options.map((o) => (
          <SelectItem key={o.ver} value={o.ver}>
            {o.installed ? o.ver : `${o.ver} — not installed`}
          </SelectItem>
        ))}
      </SelectContent>
    </Select>
  )
}
