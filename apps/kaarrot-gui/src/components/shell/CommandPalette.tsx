import {
  CommandDialog,
  CommandInput,
  CommandList,
  CommandEmpty,
  CommandGroup,
  CommandItem,
  CommandShortcut,
} from "@/components/ui/command"
import { NAV_ITEMS, SETTINGS_ITEM } from "@/lib/nav"
import { shortcut } from "@/lib/platform"
import { useUI } from "@/store/ui"
import { startAllServices, stopAllServices } from "@/lib/serviceActions"
import { useDoctor } from "@/store/doctor"
import { Play, Square, SunMoon, FolderPlus, Stethoscope } from "lucide-react"

export function CommandPalette() {
  const { paletteOpen, setPaletteOpen, setView, toggleTheme, openModal } = useUI()
  const runChecks = useDoctor((s) => s.run)

  const run = (fn: () => void | Promise<void>) => {
    void fn()
    setPaletteOpen(false)
  }

  return (
    <CommandDialog open={paletteOpen} onOpenChange={setPaletteOpen}>
      <CommandInput placeholder="Type a command or search…" />
      <CommandList>
        <CommandEmpty>No results found.</CommandEmpty>

        <CommandGroup heading="Go to">
          {[...NAV_ITEMS, SETTINGS_ITEM].map((item) => {
            const Icon = item.icon
            return (
              <CommandItem
                key={item.id}
                value={`goto ${item.label}`}
                onSelect={() => run(() => setView(item.id))}
              >
                <Icon />
                {item.label}
              </CommandItem>
            )
          })}
        </CommandGroup>

        <CommandGroup heading="Actions">
          <CommandItem
            value="start all services"
            onSelect={() => run(startAllServices)}
          >
            <Play />
            Start all services
          </CommandItem>
          <CommandItem value="stop all services" onSelect={() => run(stopAllServices)}>
            <Square />
            Stop all services
          </CommandItem>
          <CommandItem
            value="new project"
            onSelect={() => run(() => openModal({ kind: "newProject" }))}
          >
            <FolderPlus />
            New project
          </CommandItem>
          {/* Opens the screen as well as running the checks — the findings are
              the answer, and they have nowhere else to appear. */}
          <CommandItem
            value="run health checks doctor"
            onSelect={() =>
              run(() => {
                setView("doctor")
                void runChecks()
              })
            }
          >
            <Stethoscope />
            Run health checks
          </CommandItem>
          <CommandItem value="toggle theme" onSelect={() => run(toggleTheme)}>
            <SunMoon />
            Toggle theme
            <CommandShortcut>{shortcut("T")}</CommandShortcut>
          </CommandItem>
        </CommandGroup>
      </CommandList>
    </CommandDialog>
  )
}
