import type { ViewId } from "./types"
import {
  LayoutGrid,
  Server,
  FolderOpen,
  FileCode2,
  Hexagon,
  Database,
  Lock,
  Mail,
  Eye,
  Bug,
  Wrench,
  AlignLeft,
  Stethoscope,
  Settings,
  type LucideIcon,
} from "lucide-react"

export interface NavItem {
  id: ViewId
  label: string
  icon: LucideIcon
}

export const NAV_ITEMS: NavItem[] = [
  { id: "overview", label: "Overview", icon: LayoutGrid },
  { id: "services", label: "Services", icon: Server },
  { id: "projects", label: "Projects", icon: FolderOpen },
  { id: "php", label: "PHP", icon: FileCode2 },
  { id: "node", label: "Node.js", icon: Hexagon },
  { id: "database", label: "Database", icon: Database },
  { id: "ssl", label: "SSL", icon: Lock },
  { id: "mail", label: "Mail", icon: Mail },
  { id: "watcher", label: "Watcher", icon: Eye },
  { id: "debug", label: "Debug", icon: Bug },
  { id: "tooling", label: "Tooling", icon: Wrench },
  { id: "logs", label: "Logs", icon: AlignLeft },
  { id: "doctor", label: "Doctor", icon: Stethoscope },
]

export const SETTINGS_ITEM: NavItem = {
  id: "settings",
  label: "Settings",
  icon: Settings,
}
