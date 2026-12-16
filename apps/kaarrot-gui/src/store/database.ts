import { create } from "zustand"
import type { DatabaseInfo, DbClient, DbEngine, ServiceStatus } from "@/lib/types"
import {
  database as api,
  settings as settingsApi,
  subscribeDatabaseEvents,
  subscribeServiceEvents,
} from "@/lib/ipc"
import { eventGate, type EventGate } from "@/lib/eventGate"
import { useServices } from "@/store/services"

export const MAX_BACKUP_KEEP = 1000

export const DB_ENGINES: readonly {
  id: DbEngine
  label: string
  defaultPort: number
  driver: string
  dumpTool: string
  phpMyAdmin: boolean
}[] = [
  {
    id: "mysql",
    label: "MySQL",
    defaultPort: 3306,
    driver: "mysql",
    dumpTool: "mysqldump",
    phpMyAdmin: true,
  },
  {
    id: "mariadb",
    label: "MariaDB",
    defaultPort: 3307,
    driver: "mariadb",
    dumpTool: "mariadb-dump",
    phpMyAdmin: true,
  },
  {
    id: "postgres",
    label: "PostgreSQL",
    defaultPort: 5432,
    driver: "pgsql",
    dumpTool: "pg_dump",
    phpMyAdmin: false,
  },
]

export function engineInfo(engine: DbEngine) {
  return DB_ENGINES.find((e) => e.id === engine) ?? DB_ENGINES[0]
}

export function enginePort(engine: DbEngine, services: readonly ServiceStatus[]): number {
  return services.find((s) => s.id === engine)?.port || engineInfo(engine).defaultPort
}

const PHPMYADMIN_SERVER: Partial<Record<DbEngine, number>> = { mysql: 1, mariadb: 2 }

let backupSettingsLoaded = false

let watchingServer = false

let watchingDatabases = false

let listGate: EventGate = { run: (update) => update(), open: () => {} }

interface DatabaseState {
  engine: DbEngine
  databases: DatabaseInfo[]
  clients: DbClient[]
  loading: boolean
  error: string | null
  newName: string
  backupFolder: string
  backupKeep: number
  backupBusy: boolean
  hydrated: boolean
  hydrate: () => Promise<void>
  setEngine: (engine: DbEngine) => Promise<void>
  noteCreated: (name: string, engine?: DbEngine) => void
  noteDropped: (name: string, engine?: DbEngine) => void
  setNewName: (n: string) => void
  create: () => Promise<void>
  drop: (name: string) => Promise<void>
  setBackupFolder: (v: string) => void
  setBackupKeep: (v: number) => void
  commitBackupSettings: () => Promise<void>
  launchClient: (id: string) => Promise<void>
  installClient: (id: string) => Promise<void>
  openPhpMyAdmin: () => Promise<void>
  runBackup: () => Promise<string>
}

export const useDatabase = create<DatabaseState>((set, get) => ({
  engine: "mysql",
  databases: [],
  clients: [],
  loading: false,
  error: null,
  newName: "",
  backupFolder: "",
  backupKeep: 7,
  backupBusy: false,
  hydrated: false,

  hydrate: async () => {
    if (!backupSettingsLoaded) {
      backupSettingsLoaded = true
      void Promise.allSettled([
        settingsApi.get("backup_folder"),
        settingsApi.get("backup_keep"),
      ]).then(([folder, keep]) => {
        if (folder.status === "rejected" && keep.status === "rejected") {
          backupSettingsLoaded = false
          return
        }
        if (folder.status === "fulfilled" && folder.value !== null) {
          set({ backupFolder: folder.value })
        }
        const n = keep.status === "fulfilled" && keep.value !== null ? Number(keep.value) : NaN
        if (Number.isInteger(n) && n >= 1 && n <= MAX_BACKUP_KEEP) set({ backupKeep: n })
      })
    }
    if (!watchingServer) {
      watchingServer = true
      void subscribeServiceEvents({
        started: (s) => {
          if (s.id === get().engine && get().error !== null) void get().hydrate()
        },
      }).catch(() => {
        watchingServer = false
      })
    }
    if (!watchingDatabases) {
      watchingDatabases = true
      void subscribeDatabaseEvents({
        created: (name, engine) => listGate.run(() => get().noteCreated(name, engine)),
        dropped: (name, engine) => listGate.run(() => get().noteDropped(name, engine)),
      }).catch(() => {
        watchingDatabases = false
      })
    }
    if (get().hydrated) return
    const engine = get().engine
    set({ hydrated: true, loading: true, error: null })
    const gate = eventGate()
    listGate = gate
    try {
      const [databases, clients] = await Promise.all([api.list(engine), api.clients()])
      if (get().engine !== engine) return
      set({ databases, clients, loading: false })
    } catch (e) {
      if (get().engine !== engine) return
      set({ databases: [], clients: [], loading: false, error: String(e), hydrated: false })
    } finally {
      gate.open()
    }
  },

  setEngine: async (engine) => {
    if (get().engine === engine) return
    set({ engine, databases: [], error: null, hydrated: false })
    await get().hydrate()
  },

  noteCreated: (name, engine = "mysql") =>
    set((s) =>
      engine !== s.engine || s.databases.some((d) => d.name === name)
        ? {}
        : { databases: [...s.databases, { name }] },
    ),
  noteDropped: (name, engine = "mysql") =>
    set((s) =>
      engine !== s.engine ? {} : { databases: s.databases.filter((d) => d.name !== name) },
    ),

  setNewName: (newName) => set({ newName }),

  create: async () => {
    const name = get().newName.trim()
    if (!name) return
    const { databases: prev, engine } = get()
    set((s) => ({ newName: "", databases: [...s.databases, { name }] }))
    try {
      await api.create(name, engine)
    } catch (e) {
      set({ databases: prev, newName: name })
      throw e
    }
  },

  drop: async (name) => {
    const { databases: prev, engine } = get()
    set((s) => ({ databases: s.databases.filter((d) => d.name !== name) }))
    try {
      await api.drop(name, engine)
    } catch (e) {
      set({ databases: prev })
      throw e
    }
  },

  setBackupFolder: (backupFolder) => set({ backupFolder }),
  setBackupKeep: (backupKeep) => set({ backupKeep }),
  commitBackupSettings: async () => {
    const { backupFolder, backupKeep } = get()
    await settingsApi.set("backup_folder", backupFolder.trim())
    await settingsApi.set("backup_keep", String(backupKeep))
  },

  launchClient: async (id) => {
    await api.launchClient(id, get().engine)
  },
  installClient: async (id) => {
    await api.installClient(id)
  },

  openPhpMyAdmin: async () => {
    const engine = get().engine
    const server = PHPMYADMIN_SERVER[engine]
    if (server === undefined) {
      throw new Error(
        `phpMyAdmin only works with MySQL and MariaDB. Open ${engineInfo(engine).label} in one of the external clients below.`,
      )
    }
    const apache = useServices.getState().services.find((s) => s.id === "apache")
    if (!apache) {
      throw new Error(
        "Kaarrot hasn't read Apache's status yet. Open Services, then try again.",
      )
    }
    if (apache.status !== "running") {
      throw new Error(
        "Apache isn't running, and it's what serves phpMyAdmin. Start Apache in Services, then try again.",
      )
    }
    if (!apache.port) {
      throw new Error("Apache is running but hasn't reported a port yet. Try again in a moment.")
    }
    const host = apache.port === 80 ? "localhost" : `localhost:${apache.port}`
    const query = server === 1 ? "" : `/?server=${server}`
    await api.openUrl(`http://${host}/phpmyadmin${query}`)
  },

  runBackup: async () => {
    set({ backupBusy: true })
    try {
      return await api.backupNow(get().backupFolder, get().backupKeep, get().engine)
    } finally {
      set({ backupBusy: false })
    }
  },
}))
