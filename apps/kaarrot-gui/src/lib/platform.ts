export const modKey: string =
  typeof navigator !== "undefined" && navigator.platform.startsWith("Mac") ? "⌘" : "Ctrl"

export function shortcut(key: string): string {
  return modKey === "⌘" ? `⌘${key}` : `Ctrl+${key}`
}
