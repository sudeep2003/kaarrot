import { Component, type ErrorInfo, type ReactNode } from "react"
import { AlertTriangle } from "lucide-react"
import { Button } from "@/components/ui/button"

interface ErrorBoundaryProps {
  scope: "screen" | "window"
  children: ReactNode
}

interface ErrorBoundaryState {
  error: Error | null
}

export class ErrorBoundary extends Component<ErrorBoundaryProps, ErrorBoundaryState> {
  state: ErrorBoundaryState = { error: null }

  static getDerivedStateFromError(error: unknown): ErrorBoundaryState {
    return { error: error instanceof Error ? error : new Error(String(error)) }
  }

  componentDidCatch(error: unknown, info: ErrorInfo) {
    console.error(`Kaarrot ${this.props.scope} failed to render`, error, info.componentStack)
  }

  render() {
    const { error } = this.state
    if (!error) return this.props.children

    const panel = (
      <div
        role="alert"
        className="w-full max-w-xl rounded-xl border border-destructive/40 bg-card p-6 text-foreground"
      >
        <p className="flex items-center gap-2 text-[13px] font-bold">
          <AlertTriangle className="size-4 text-destructive" />
          {this.props.scope === "screen"
            ? "This screen hit an unexpected error"
            : "Kaarrot's window hit an unexpected error"}
        </p>
        <p className="mt-1.5 text-[12px] leading-relaxed text-muted-foreground">
          Your services and sites keep running — only this view failed.{" "}
          {this.props.scope === "screen"
            ? "Try again, pick another screen, or reload Kaarrot if it keeps happening."
            : "Try again, or reload Kaarrot."}
        </p>
        <pre className="mt-3 max-h-40 overflow-auto whitespace-pre-wrap rounded-lg bg-muted p-3 font-mono text-[11.5px] text-muted-foreground">
          {error.message}
        </pre>
        <div className="mt-4 flex gap-3">
          <Button variant="secondary" onClick={() => this.setState({ error: null })}>
            Try again
          </Button>
          <Button onClick={() => window.location.reload()}>Reload Kaarrot</Button>
        </div>
      </div>
    )

    return this.props.scope === "screen" ? (
      <div className="flex flex-1 items-start justify-center overflow-auto p-6">{panel}</div>
    ) : (
      <div className="flex h-screen items-center justify-center bg-background p-6">{panel}</div>
    )
  }
}
