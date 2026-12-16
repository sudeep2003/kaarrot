import { useState } from "react"
import { Plus, TriangleAlert, X } from "lucide-react"

import { Badge } from "@/components/ui/badge"
import { Button } from "@/components/ui/button"
import { Input } from "@/components/ui/input"
import { TLD, isWildcard, normalizeDomain } from "@/lib/domains"
import { cn } from "@/lib/utils"

function DomainRow({
  name,
  primary = false,
  onRemove,
}: {
  name: string
  primary?: boolean
  onRemove?: () => void
}) {
  const wildcard = isWildcard(name)
  return (
    <div className="flex items-center gap-2 rounded-lg border border-border bg-background px-2.5 py-1.5">
      <span className="min-w-0 flex-1 truncate font-mono text-[12px] text-foreground" title={name}>
        {name}
      </span>
      {primary && (
        <Badge variant="outline" className="shrink-0">
          primary
        </Badge>
      )}
      {wildcard && (
        <Badge
          variant="outline"
          className="shrink-0 border-warning/40 text-warning"
          title="Apache and Nginx will match this name, but Windows cannot resolve it — see the note below."
        >
          <TriangleAlert aria-hidden />
          won&rsquo;t resolve
        </Badge>
      )}
      {onRemove && (
        <Button
          type="button"
          variant="ghost"
          size="icon"
          className="size-6 shrink-0"
          onClick={onRemove}
          aria-label={`Remove ${name}`}
        >
          <X aria-hidden />
        </Button>
      )}
    </div>
  )
}

export function SiteDomains({
  primary,
  domains,
  onChange,
  ssl,
  disabled = false,
  error,
}: {
  primary: string
  domains: string[]
  onChange: (next: string[]) => void
  ssl: boolean
  disabled?: boolean
  error?: string | null
}) {
  const [draft, setDraft] = useState("")
  const [localError, setLocalError] = useState<string | null>(null)

  const parsed = draft.trim() === "" ? null : normalizeDomain(draft)
  const preview = parsed && "fqdn" in parsed ? parsed.fqdn : null
  const previewError = parsed && "error" in parsed ? parsed.error : null

  const add = () => {
    const result = normalizeDomain(draft)
    if ("error" in result) {
      setLocalError(result.error)
      return
    }
    if (result.fqdn === primary) {
      setLocalError(`${result.fqdn} is already this site's primary domain`)
      return
    }
    if (domains.includes(result.fqdn)) {
      setLocalError(`${result.fqdn} is already on the list`)
      return
    }
    setLocalError(null)
    setDraft("")
    onChange([...domains, result.fqdn])
  }

  const remove = (name: string) => {
    setLocalError(null)
    onChange(domains.filter((d) => d !== name))
  }

  const hasWildcard = domains.some(isWildcard)
  const shown = localError ?? error ?? null

  return (
    <div className="flex flex-col gap-2">
      <DomainRow name={primary} primary />
      {domains.map((name) => (
        <DomainRow key={name} name={name} onRemove={disabled ? undefined : () => remove(name)} />
      ))}

      <div className="flex items-center gap-2">
        <Input
          value={draft}
          disabled={disabled}
          placeholder={`www.${primary.replace(`.${TLD}`, "")}`}
          aria-label="Add a domain"
          aria-invalid={previewError !== null || localError !== null}
          onChange={(e) => {
            setDraft(e.target.value)
            setLocalError(null)
          }}
          onKeyDown={(e) => {
            if (e.key === "Enter") {
              e.preventDefault()
              add()
            }
          }}
        />
        <Button
          type="button"
          variant="secondary"
          size="icon"
          disabled={disabled || preview === null}
          onClick={add}
          aria-label="Add this domain"
        >
          <Plus aria-hidden />
        </Button>
      </div>

      {/* Live normalisation: `example.com` becomes `example.com.test`, and the
          user sees that before committing rather than after saving. */}
      {preview && (
        <p className="text-[11.5px] text-muted-foreground">
          Adds <span className="font-mono text-foreground">{preview}</span>
          {isWildcard(preview) && " — served, but not resolvable on Windows"}
        </p>
      )}
      {previewError && !localError && (
        <p className="text-[11.5px] text-muted-foreground">{previewError}</p>
      )}

      {shown && (
        <p role="alert" className="text-[11.5px] leading-relaxed text-destructive">
          {shown}
        </p>
      )}

      <p className="text-[11.5px] leading-relaxed text-muted-foreground">
        Every name lives under <span className="font-mono">.{TLD}</span>. Each one gets a hosts-file
        entry and joins this site&rsquo;s virtual host, so they all serve the same folder. Two sites
        cannot claim the same name — saving is refused if one already does.
      </p>

      {hasWildcard && (
        <p
          className={cn(
            "rounded-lg border border-warning/40 bg-warning/10 p-2.5",
            "text-[11.5px] leading-relaxed text-warning"
          )}
        >
          <TriangleAlert className="mr-1 inline size-3.5 align-[-2px]" aria-hidden />
          Apache and Nginx will match a wildcard, but Windows will not resolve one: a hosts file has
          no wildcard syntax, and Kaarrot&rsquo;s DNS responder does not run on Windows. Add each
          subdomain you actually use as its own domain above.
        </p>
      )}

      {ssl && domains.length > 0 && (
        <p className="text-[11.5px] leading-relaxed text-muted-foreground">
          The HTTPS certificate names <span className="font-mono">{primary}</span> only, so the
          browser will warn on the other names. They work over plain HTTP.
        </p>
      )}
    </div>
  )
}
