import { useEffect } from "react"
import { toast } from "sonner"
import { TooltipProvider } from "@/components/ui/tooltip"
import { Toaster } from "@/components/ui/sonner"
import { TitleBar } from "@/components/shell/TitleBar"
import { Sidebar } from "@/components/shell/Sidebar"
import { CommandPalette } from "@/components/shell/CommandPalette"
import { Modals } from "@/components/modals/Modals"
import { ProjectDrawer } from "@/components/shell/ProjectDrawer"
import { FirstRunWizard } from "@/components/first-run/FirstRunWizard"
import { ErrorBoundary } from "@/components/shell/ErrorBoundary"
import { DaemonBanner } from "@/components/shell/DaemonBanner"
import { OverviewScreen } from "@/screens/OverviewScreen"
import { ServicesScreen } from "@/screens/ServicesScreen"
import { ProjectsScreen } from "@/screens/ProjectsScreen"
import { PhpScreen } from "@/screens/PhpScreen"
import { NodeScreen } from "@/screens/NodeScreen"
import { DatabaseScreen } from "@/screens/DatabaseScreen"
import { SslScreen } from "@/screens/SslScreen"
import { MailScreen } from "@/screens/MailScreen"
import { WatcherScreen } from "@/screens/WatcherScreen"
import { DebugScreen } from "@/screens/DebugScreen"
import { ToolingScreen } from "@/screens/ToolingScreen"
import { LogsScreen } from "@/screens/LogsScreen"
import { DoctorScreen } from "@/screens/DoctorScreen"
import { SettingsScreen } from "@/screens/SettingsScreen"
import { subscribeTrayCommands } from "@/lib/ipc"
import { startAllServices } from "@/lib/serviceActions"
import { useUI } from "@/store/ui"
import { useServices } from "@/store/services"
import { useProjects } from "@/store/projects"
import { useSettings } from "@/store/settings"
import { usePhp } from "@/store/php"
import { useDatabase } from "@/store/database"
import { useLogs } from "@/store/logs"
import { useMail } from "@/store/mail"
import { useDebug } from "@/store/debug"
import { useNode } from "@/store/node"
import { useWatcher } from "@/store/watcher"
import { useSystem } from "@/store/system"
import { useSsl } from "@/store/ssl"
import { useTooling } from "@/store/tooling"
import { useDoctor } from "@/store/doctor"
import { useDaemon } from "@/store/daemon"
import { useUpdates } from "@/store/updates"

function CurrentScreen() {
  const view = useUI((s) => s.view)
  switch (view) {
    case "overview":
      return <OverviewScreen />
    case "services":
      return <ServicesScreen />
    case "projects":
      return <ProjectsScreen />
    case "php":
      return <PhpScreen />
    case "node":
      return <NodeScreen />
    case "database":
      return <DatabaseScreen />
    case "ssl":
      return <SslScreen />
    case "mail":
      return <MailScreen />
    case "watcher":
      return <WatcherScreen />
    case "debug":
      return <DebugScreen />
    case "tooling":
      return <ToolingScreen />
    case "logs":
      return <LogsScreen />
    case "doctor":
      return <DoctorScreen />
    case "settings":
      return <SettingsScreen />
  }
}

export function App() {
  const { theme, setTheme, toggleTheme, setPaletteOpen, setView, view } = useUI()
  const hydrateServices = useServices((s) => s.hydrate)
  const hydrateProjects = useProjects((s) => s.hydrate)
  const hydrateSettings = useSettings((s) => s.hydrate)
  const hydratePhp = usePhp((s) => s.hydrate)
  const hydrateDatabase = useDatabase((s) => s.hydrate)
  const hydrateLogs = useLogs((s) => s.hydrate)
  const hydrateMail = useMail((s) => s.hydrate)
  const hydrateDebug = useDebug((s) => s.hydrate)
  const hydrateNode = useNode((s) => s.hydrate)
  const hydrateWatcher = useWatcher((s) => s.hydrate)
  const hydrateSystem = useSystem((s) => s.hydrate)
  const hydrateSsl = useSsl((s) => s.hydrate)
  const hydrateTooling = useTooling((s) => s.hydrate)
  const hydrateDoctor = useDoctor((s) => s.hydrate)
  const hydrateDaemon = useDaemon((s) => s.hydrate)
  const hydrateUpdates = useUpdates((s) => s.hydrate)

  useEffect(() => {
    void hydrateServices()
    void hydrateProjects()
    void hydrateSettings()
    void hydratePhp()
    void hydrateDatabase()
    void hydrateLogs()
    void hydrateMail()
    void hydrateDebug()
    void hydrateNode()
    void hydrateWatcher()
    void hydrateSystem()
    void hydrateSsl()
    void hydrateTooling()
    void hydrateDoctor()
    void hydrateDaemon()
    void hydrateUpdates()
  }, [
    hydrateServices,
    hydrateProjects,
    hydrateSettings,
    hydratePhp,
    hydrateDatabase,
    hydrateLogs,
    hydrateMail,
    hydrateDebug,
    hydrateNode,
    hydrateWatcher,
    hydrateSystem,
    hydrateSsl,
    hydrateTooling,
    hydrateDoctor,
    hydrateDaemon,
    hydrateUpdates,
  ])

  useEffect(() => {
    let unlisten: (() => void) | undefined
    let cancelled = false
    void subscribeTrayCommands({
      startAll: () => void startAllServices(),
      openProjects: () => setView("projects"),
    })
      .then((u) => {
        if (cancelled) u()
        else unlisten = u
      })
      .catch((e: unknown) => {
        toast.error(
          `Kaarrot couldn't listen for tray menu commands: ${String(e)} — ` +
            `the tray's "Start all services" and "Open projects" will do nothing ` +
            `until you restart the app. Both work from this window meanwhile.`,
        )
      })
    return () => {
      cancelled = true
      unlisten?.()
    }
  }, [setView])

  useEffect(() => {
    setTheme(theme)
  }, [theme, setTheme])

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (!(e.metaKey || e.ctrlKey) || e.altKey || e.shiftKey) return
      const key = e.key.toLowerCase()
      if (key === "k") {
        e.preventDefault()
        setPaletteOpen(true)
      } else if (key === "t") {
        e.preventDefault()
        toggleTheme()
      }
    }
    window.addEventListener("keydown", onKey)
    return () => window.removeEventListener("keydown", onKey)
  }, [setPaletteOpen, toggleTheme])

  return (
    <TooltipProvider delay={300}>
      <div className="flex h-screen flex-col overflow-hidden bg-background text-foreground">
        <TitleBar />
        <DaemonBanner />
        <div className="flex min-h-0 flex-1">
          <Sidebar />
          <main className="flex min-w-0 flex-1 flex-col overflow-hidden">
            {/* Keyed by view: moving to another screen starts it afresh. */}
            <ErrorBoundary key={view} scope="screen">
              <CurrentScreen />
            </ErrorBoundary>
          </main>
        </div>
      </div>
      <CommandPalette />
      <Modals />
      <ProjectDrawer />
      <FirstRunWizard />
      <Toaster position="bottom-right" />
    </TooltipProvider>
  )
}
