import { afterEach, describe, expect, it, vi } from "vitest"
import { act } from "react"
import { createRoot, type Root } from "react-dom/client"
import { ExtensionChip } from "./ExtensionChip"
import type { PhpExtension } from "@/lib/types"

;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true

const ext = (over: Partial<PhpExtension> = {}): PhpExtension => ({
  name: "intl",
  zend: false,
  on: false,
  loaded: false,
  locked: null,
  ...over,
})

let root: Root | undefined
let host: HTMLDivElement | undefined

function render(node: React.ReactNode) {
  host = document.createElement("div")
  document.body.appendChild(host)
  root = createRoot(host)
  act(() => root?.render(node))
  return host
}

afterEach(() => {
  act(() => root?.unmount())
  host?.remove()
})

const click = (el: Element) =>
  act(() => {
    el.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true }))
  })

describe("ExtensionChip — the whole chip is the toggle (bug 19)", () => {
  it("toggles on from a click anywhere on it, including the name", () => {
    const onToggle = vi.fn()
    const host = render(<ExtensionChip ext={ext()} version="8.4" busy={false} onToggle={onToggle} />)
    const chip = host.querySelector<HTMLButtonElement>('[role="switch"]')
    expect(chip?.getAttribute("aria-checked")).toBe("false")
    const name = host.querySelector(".font-mono")
    expect(name?.textContent).toBe("intl")
    click(name!)
    expect(onToggle).toHaveBeenCalledWith("intl", true)
  })

  it("asks to switch off when it is on", () => {
    const onToggle = vi.fn()
    const host = render(
      <ExtensionChip ext={ext({ on: true, loaded: true })} version="8.4" busy={false} onToggle={onToggle} />,
    )
    const chip = host.querySelector<HTMLButtonElement>('[role="switch"]')
    expect(chip?.getAttribute("aria-checked")).toBe("true")
    click(chip!)
    expect(onToggle).toHaveBeenCalledWith("intl", false)
  })

  it("is disabled, with the reason, when locked — and while the daemon works", () => {
    const onToggle = vi.fn()
    const host = render(
      <ExtensionChip
        ext={ext({ name: "mysqli", on: true, loaded: true, locked: "Always on" })}
        version="8.4"
        busy={false}
        onToggle={onToggle}
      />,
    )
    const chip = host.querySelector<HTMLButtonElement>('[role="switch"]')
    expect(chip?.disabled).toBe(true)
    expect(chip?.title).toBe("Always on")
    click(chip!)
    expect(onToggle).not.toHaveBeenCalled()

    act(() => root?.render(<ExtensionChip ext={ext()} version="8.4" busy onToggle={onToggle} />))
    expect(host.querySelector<HTMLButtonElement>('[role="switch"]')?.disabled).toBe(true)
  })

  it("says when PHP did not load an extension that is on", () => {
    const host = render(
      <ExtensionChip ext={ext({ on: true, loaded: false })} version="8.4" busy={false} onToggle={() => {}} />,
    )
    expect(host.textContent).toContain("not loaded")
  })
})
