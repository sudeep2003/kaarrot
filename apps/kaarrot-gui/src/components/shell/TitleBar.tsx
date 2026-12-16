import { Search, Sun, Moon, PanelBottom, Minus, Square, X, Play, FolderOpen, LogOut, Power } from "lucide-react"
import { toast } from "sonner"
import { useUI } from "@/store/ui"
import { useServices } from "@/store/services"
import { startAllServices, toggleService } from "@/lib/serviceActions"
import { cn } from "@/lib/utils"
import { winMinimize, winToggleMaximize, winHideToTray, appQuit, appQuitAndStop } from "@/lib/tauri"
import { Popover, PopoverTrigger, PopoverContent } from "@/components/ui/popover"
import { modKey } from "@/lib/platform"
import { KaarrotMark } from "@/components/shell/KaarrotMark"

function windowAction(what: string, action: () => Promise<void>) {
  return () => {
    action().catch((e: unknown) => {
      toast.error(`Kaarrot couldn't ${what}: ${String(e)}`)
    })
  }
}

const metaKey = modKey

const SHOW_COMMAND_BAR = false

function ChromeButton({
  onClick,
  title,
  danger,
  children,
}: {
  onClick?: () => void
  title: string
  danger?: boolean
  children: React.ReactNode
}) {
  return (
    <button
      title={title}
      onClick={onClick}
      className={cn(
        "grid h-[26px] w-[26px] place-items-center rounded-md text-muted-foreground transition-colors",
        danger
          ? "hover:bg-destructive hover:text-white"
          : "hover:bg-secondary hover:text-foreground",
      )}
    >
      {children}
    </button>
  )
}

function TrayAction({
  icon: Icon,
  onClick,
  danger,
  children,
}: {
  icon: React.ComponentType<{ className?: string }>
  onClick: () => void
  danger?: boolean
  children: React.ReactNode
}) {
  return (
    <button
      onClick={onClick}
      className={cn(
        "flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-xs text-foreground",
        danger ? "hover:bg-destructive/15 hover:text-destructive" : "hover:bg-secondary",
      )}
    >
      <Icon className="size-3.5 flex-none text-muted-foreground" />
      <span className="flex-1">{children}</span>
    </button>
  )
}

function TrayMenu() {
  const services = useServices((s) => s.services)
  const setView = useUI((s) => s.setView)
  return (
    <PopoverContent
      align="end"
      sideOffset={8}
      className="w-60 p-1.5"
    >
      <div className="px-2 pb-1 pt-1.5 text-[10px] font-semibold uppercase tracking-wider text-muted-foreground">
        Kaarrot tray
      </div>
      {services.map((s) => {
        const isDerived = s.id === "php"
        return (
          <button
            key={s.id}
            onClick={() => {
              if (!isDerived) void toggleService(s.id)
            }}
            disabled={isDerived}
            title={isDerived ? "Starts and stops with Apache and Nginx" : undefined}
            className={cn(
              "flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-xs text-foreground",
              isDerived ? "cursor-default" : "hover:bg-secondary",
            )}
          >
            <span
              className={cn(
                "size-1.5 rounded-full",
                s.status === "running" ? "bg-success" : "bg-border",
              )}
            />
            <span className="flex-1">{s.name}</span>
            <span className="text-[10.5px] text-muted-foreground">
              {isDerived ? "auto" : s.status === "running" ? "stop" : "start"}
            </span>
          </button>
        )
      })}
      <div className="my-1.5 h-px bg-border" />
      <TrayAction icon={Play} onClick={() => void startAllServices()}>
        Start all services
      </TrayAction>
      <TrayAction icon={FolderOpen} onClick={() => setView("projects")}>
        Open projects
      </TrayAction>
      <div className="my-1.5 h-px bg-border" />
      {/* Quits for real — the title bar's ✕ is the one that closes to the tray.
          Same exit as the native tray menu's "Quit Kaarrot". */}
      <TrayAction icon={LogOut} onClick={windowAction("quit", appQuit)} danger>
        Quit Kaarrot
      </TrayAction>
      {/* Ends the background service and every service with it, then quits —
          the native tray menu's "Quit and stop services". */}
      <TrayAction
        icon={Power}
        onClick={windowAction("quit and stop its services", appQuitAndStop)}
        danger
      >
        Quit and stop services
      </TrayAction>
    </PopoverContent>
  )
}

export function TitleBar() {
  const { theme, toggleTheme, setPaletteOpen, trayOpen, setTrayOpen } = useUI()

  return (
    <header
      data-tauri-drag-region
      className="flex h-[42px] flex-none items-center gap-3 border-b border-border bg-card px-3"
    >
      <div className="flex min-w-[186px] items-center gap-2">
        <KaarrotMark size={20} />
        <div className="text-[14px] font-extrabold tracking-tight">Kaarrot</div>
        <div className="mt-px text-[11px] text-muted-foreground">
          Fresh PHP Development
        </div>
      </div>

      {SHOW_COMMAND_BAR ? (
        <button
          onClick={() => setPaletteOpen(true)}
          className="mx-auto flex h-[26px] max-w-[420px] flex-1 items-center gap-2 rounded-md border border-border bg-background px-2.5 text-[11.5px] text-muted-foreground transition-colors hover:border-primary"
        >
          <Search className="size-3" />
          <span className="flex-1 text-left">Search or run a command…</span>
          <kbd className="rounded border border-border bg-secondary px-1.5 py-px font-mono text-[10px]">
            {metaKey} K
          </kbd>
        </button>
      ) : (
        <div className="flex-1" />
      )}

      <div className="flex min-w-[186px] items-center justify-end gap-1.5">
        <ChromeButton title="Toggle theme" onClick={toggleTheme}>
          {theme === "dark" ? (
            <Sun className="size-[15px]" />
          ) : (
            <Moon className="size-[15px]" />
          )}
        </ChromeButton>

        <Popover open={trayOpen} onOpenChange={setTrayOpen}>
          <PopoverTrigger
            title="System tray"
            className="grid h-[26px] w-[26px] place-items-center rounded-md text-muted-foreground transition-colors hover:bg-secondary hover:text-foreground"
          >
            <PanelBottom className="size-[15px]" />
          </PopoverTrigger>
          <TrayMenu />
        </Popover>

        <div className="mx-1 h-4 w-px bg-border" />
        <ChromeButton
          title="Minimize"
          onClick={windowAction("minimize the window", winMinimize)}
        >
          <Minus className="size-[13px]" />
        </ChromeButton>
        <ChromeButton
          title="Maximize"
          onClick={windowAction("resize the window", winToggleMaximize)}
        >
          <Square className="size-[11px]" />
        </ChromeButton>
        <ChromeButton
          title="Close to tray"
          onClick={windowAction("close to the tray", winHideToTray)}
          danger
        >
          <X className="size-[13px]" />
        </ChromeButton>
      </div>
    </header>
  )
}
