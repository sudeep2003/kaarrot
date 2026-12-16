import { toast } from "sonner"
import { useProjects } from "@/store/projects"
import { openProjectFlow } from "@/lib/projectSignals"

export async function deleteProject(id: string): Promise<void> {
  const project = useProjects.getState().projects.find((p) => p.id === id)
  const label = project?.name ?? "the project"
  const flow = openProjectFlow(project?.url ?? null)
  const pending = toast.loading(`Deleting ${label}…`)
  try {
    await useProjects.getState().remove(id)
    const { warnings } = await flow.settle()
    if (warnings.length === 0) {
      toast.success(`Deleted ${label}`, { id: pending })
    } else {
      toast.warning(`Deleted ${label}, but: ${warnings.map((w) => w.message).join(" · ")}`, {
        id: pending,
      })
    }
  } catch (e) {
    toast.error(
      `Couldn't delete ${label}: ${String(e)} — it is still listed; check that kaarrotd is running, then try again.`,
      { id: pending },
    )
  } finally {
    flow.release()
  }
}
