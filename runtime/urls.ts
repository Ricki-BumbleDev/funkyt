/** Path + query: what identifies a rendered page. The fragment never reaches the server. */
export const pageKey = (url: string | URL): string => {
  const u = new URL(url, location.href)
  return u.pathname + u.search
}

/** A click that opens a link in place, not in a new tab or window. */
export const isPlainClick = (event: MouseEvent): boolean =>
  event.button === 0 && !event.metaKey && !event.ctrlKey && !event.shiftKey && !event.altKey

export const linkFrom = (target: EventTarget | null): HTMLAnchorElement | null => {
  const link = target instanceof Element ? target.closest('a[href]') : null
  return link instanceof HTMLAnchorElement ? link : null
}

/** Whether a click on this link should become a fetch + morph instead of a full page load. */
export const isMorphableLink = (link: HTMLAnchorElement): boolean => {
  if (link.target && link.target !== '_self') return false
  if (link.hasAttribute('download') || link.closest('[data-morph="false"]')) return false
  const url = new URL(link.href)
  if (url.origin !== location.origin) return false
  if (/\.(?!html?$)[a-z0-9]+$/i.test(url.pathname)) return false
  // Same page, different fragment: let the browser jump to the anchor.
  if (url.hash && pageKey(url) === pageKey(location.href)) return false
  return true
}

export const onIdle = (fn: () => void): void => {
  if ('requestIdleCallback' in window) requestIdleCallback(fn, { timeout: 2000 })
  else setTimeout(fn, 200)
}
