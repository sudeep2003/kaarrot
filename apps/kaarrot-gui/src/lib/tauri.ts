async function getWin() {
  try {
    const { getCurrentWindow } = await import("@tauri-apps/api/window")
    return getCurrentWindow()
  } catch {
    return null
  }
}

export const winMinimize = async () => {
  await (await getWin())?.minimize()
}
export const winToggleMaximize = async () => {
  await (await getWin())?.toggleMaximize()
}
export const winHideToTray = async () => {
  await (await getWin())?.close()
}

export const appQuit = async () => {
  const { invoke } = await import("@tauri-apps/api/core")
  await invoke("quit_app")
}

export const appQuitAndStop = async () => {
  const { invoke } = await import("@tauri-apps/api/core")
  await invoke("quit_and_stop_app")
}
