export const BLOCK_REMOTE_CONTENT_CSP =
  "default-src 'none'; img-src data:; style-src 'unsafe-inline'; font-src data:; media-src data:"

const REMOTE_REFERENCE =
  /(?:\bsrc|\bsrcset|\bbackground|\bposter)\s*=\s*["']?\s*(?:https?:)?\/\/|url\(\s*["']?\s*(?:https?:)?\/\/|<link\b[^>]*\bhref\s*=\s*["']?\s*(?:https?:)?\/\//i

export function hasRemoteContent(html: string): boolean {
  return REMOTE_REFERENCE.test(html)
}

export function prepareMailHtml(html: string, allowRemote: boolean): string {
  const doc = new DOMParser().parseFromString(html, "text/html")
  doc.querySelectorAll("meta[http-equiv]").forEach((meta) => {
    if (meta.getAttribute("http-equiv")?.trim().toLowerCase() === "refresh") meta.remove()
  })
  if (!allowRemote) {
    const csp = doc.createElement("meta")
    csp.setAttribute("http-equiv", "Content-Security-Policy")
    csp.setAttribute("content", BLOCK_REMOTE_CONTENT_CSP)
    doc.head.prepend(csp)
  }
  return `<!doctype html>${doc.documentElement.outerHTML}`
}
