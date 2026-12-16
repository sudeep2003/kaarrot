export async function pickFolder(title: string, defaultPath?: string): Promise<string | null> {
  const { open } = await import("@tauri-apps/plugin-dialog")
  const picked = await open({
    directory: true,
    multiple: false,
    title,
    ...(defaultPath ? { defaultPath } : {}),
  })
  return typeof picked === "string" ? picked : null
}

export async function defaultProjectsFolder(): Promise<string> {
  const { homeDir, join } = await import("@tauri-apps/api/path")
  return join(await homeDir(), "Kaarrot")
}

export function joinPath(base: string, name: string): string {
  const sep = base.includes("\\") ? "\\" : "/"
  return base.replace(/[\\/]+$/, "") + sep + name
}
