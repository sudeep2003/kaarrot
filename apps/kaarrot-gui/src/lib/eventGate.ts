export interface EventGate {
  run: (update: () => void) => void
  open: () => void
}

export function eventGate(): EventGate {
  let open = false
  const held: Array<() => void> = []
  return {
    run: (update) => {
      if (open) update()
      else held.push(update)
    },
    open: () => {
      open = true
      for (const update of held.splice(0)) update()
    },
  }
}
