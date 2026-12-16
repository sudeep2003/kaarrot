import { cn } from "@/lib/utils"

export function Panel({
  className,
  children,
}: {
  className?: string
  children: React.ReactNode
}) {
  return (
    <div className={cn("rounded-xl border border-border bg-card p-3.5", className)}>
      {children}
    </div>
  )
}

export function StatCard({
  onClick,
  className,
  children,
}: {
  onClick?: () => void
  className?: string
  children: React.ReactNode
}) {
  return (
    <button
      onClick={onClick}
      className={cn(
        "rounded-xl border border-border bg-card p-3.5 text-left transition-colors hover:border-primary",
        className,
      )}
    >
      {children}
    </button>
  )
}

export function Unavailable({
  title,
  className,
  children,
}: {
  title: string
  className?: string
  children?: React.ReactNode
}) {
  return (
    <div
      className={cn(
        "rounded-lg border border-dashed border-border px-3.5 py-3",
        className,
      )}
    >
      <p className="text-[12.5px] font-semibold text-foreground/70">{title}</p>
      {children ? (
        <p className="mt-1.5 text-[11.5px] leading-relaxed text-muted-foreground">
          {children}
        </p>
      ) : null}
    </div>
  )
}

export function ScreenHeader({
  title,
  subtitle,
  children,
}: {
  title: string
  subtitle?: React.ReactNode
  children?: React.ReactNode
}) {
  return (
    <div className="flex flex-wrap items-center gap-2.5">
      <h1 className="text-[17px] font-bold tracking-tight">{title}</h1>
      {subtitle ? (
        <span className="text-[11.5px] text-muted-foreground">{subtitle}</span>
      ) : null}
      <div className="flex-1" />
      {children}
    </div>
  )
}
