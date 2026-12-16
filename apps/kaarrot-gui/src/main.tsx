import React from "react"
import ReactDOM from "react-dom/client"

import "@fontsource-variable/sora"
import "@fontsource-variable/source-code-pro"

import "./index.css"
import { App } from "./App"
import { ErrorBoundary } from "@/components/shell/ErrorBoundary"

ReactDOM.createRoot(document.getElementById("root")!).render(
  <React.StrictMode>
    <ErrorBoundary scope="window">
      <App />
    </ErrorBoundary>
  </React.StrictMode>,
)
