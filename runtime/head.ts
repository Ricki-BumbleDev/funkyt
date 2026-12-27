const described = 'meta, link:not([rel~="stylesheet"], [rel~="preload"], [rel~="modulepreload"]), script[type="application/ld+json"]'

// Only what came with a page is replaced, not what scripts have added to the <head>.
let current = [...document.head.querySelectorAll(described)]

/** Brings the language of the document and what its `<head>` says about the page up to date. */
export const updateHead = (doc: Document): void => {
  document.title = doc.title
  for (const name of ['lang', 'dir']) {
    const value = doc.documentElement.getAttribute(name)
    if (value === null) document.documentElement.removeAttribute(name)
    else document.documentElement.setAttribute(name, value)
  }
  const old = new Set(current)
  current = [...doc.head.querySelectorAll(described)].map((next) => {
    const same = [...old].find((element) => element.isEqualNode(next))
    if (same) old.delete(same)
    else document.head.append(next)
    return same ?? next
  })
  for (const element of old) element.remove()
  rememberLanguage()
}

/** Whether the current page names this URL as its own in another language. */
export const isTranslation = (url: URL): boolean =>
  [...document.head.querySelectorAll<HTMLLinkElement>('link[rel="alternate"][hreflang]')].some(
    (link) => new URL(link.href).pathname === url.pathname,
  )

/**
 * The host's language redirects follow this cookie before the browser's languages, so a visit to
 * / opens the language read last.
 */
export const rememberLanguage = (): void => {
  const cookie = document.querySelector<HTMLMetaElement>('meta[name="funkyt-lang-cookie"]')?.content
  if (cookie) document.cookie = `${cookie}=${document.documentElement.lang}; path=/; max-age=31536000; samesite=lax`
}
