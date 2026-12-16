import { cn } from "@/lib/utils"

const LEAF =
  "M32 21.5 C27.6 16 27.4 8.6 31.8 3.8 C35.9 8.7 35.6 16.2 32 21.5 Z"
const BODY =
  "M23.5 25 C23.5 18.6 40.5 18.6 40.5 25 C40.5 37 35.6 50.6 32.9 56.2 C32.5 57.1 31.5 57.1 31.1 56.2 C28.4 50.6 23.5 37 23.5 25 Z"
const RIDGES =
  "M26.8 32 Q32 33.4 37.2 32 M28.5 40.5 Q32 41.6 35.5 40.5 M29.8 48 Q32 48.9 34.2 48"
const SHINE = "M27.3 26.5 Q26.5 32.5 28.3 38.5"

export function KaarrotMark({
  size = 20,
  mono = false,
  className,
}: {
  size?: number
  mono?: boolean
  className?: string
}) {
  const body = mono ? "currentColor" : "var(--primary)"
  const leaf = mono ? "currentColor" : "var(--success)"
  const leafBack = mono
    ? "currentColor"
    : "color-mix(in srgb, var(--success) 82%, black)"
  const leafMid = mono
    ? "currentColor"
    : "color-mix(in srgb, var(--success) 91%, black)"

  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 64 64"
      aria-hidden
      className={cn("shrink-0", className)}
    >
      <g transform="rotate(36 32 34)">
        <path d={LEAF} fill={leafBack} transform="rotate(-30 32 21.5)" />
        <path d={LEAF} fill={leafMid} transform="rotate(27 32 21.5)" />
        <path d={LEAF} fill={leaf} />
        <path d={BODY} fill={body} />
        <path
          d={RIDGES}
          fill="none"
          stroke="#00000030"
          strokeWidth={2.4}
          strokeLinecap="round"
        />
        {!mono && (
          <path
            d={SHINE}
            fill="none"
            stroke="#ffffff2e"
            strokeWidth={2}
            strokeLinecap="round"
          />
        )}
      </g>
    </svg>
  )
}
