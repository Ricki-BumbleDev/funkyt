import { isMorphableLink, linkFrom, onIdle, pageKey } from './urls'

export type Page = {
  /** Final URL after redirects (never includes a fragment). */
  url: string
  /** null when the response is not an HTML document. */
  html: string | null
}

export const fetchPage = async (url: URL, signal?: AbortSignal): Promise<Page> => {
  const res = await fetch(url, { signal, headers: { Accept: 'text/html, application/xhtml+xml' } })
  const isHtml = res.headers.get('Content-Type')?.includes('text/html') ?? false
  return { url: res.url, html: isHtml ? await res.text() : null }
}

// instant.page waits 65ms on hover: long enough to skip links the cursor merely
// crosses, short enough to still win a few hundred ms before the click lands.
const HOVER_DELAY_MS = 65
const TTL_MS = 15_000
const MAX_ENTRIES = 30

const cache = new Map<string, { at: number; page: Promise<Page>; mainImage: boolean }>()

const cacheKey = (url: URL): string => {
  const u = new URL(url)
  u.hash = ''
  return u.href
}

const constrainedConnection = (): boolean => {
  const connection = (navigator as Navigator & { connection?: { saveData?: boolean; effectiveType?: string } }).connection
  return connection?.saveData === true || /2g$/.test(connection?.effectiveType ?? '')
}

// Without it, the picture would only start loading once the page is morphed in, and its place
// would stay empty until it arrives.
const preloadMainImage = (page: Promise<Page>): void => {
  page.then(({ html }) => {
    const img = html && new DOMParser().parseFromString(html, 'text/html').querySelector<HTMLImageElement>('img[fetchpriority="high"]')
    if (!img) return
    const preload = new Image()
    preload.sizes = img.sizes
    preload.srcset = img.srcset
    preload.src = img.getAttribute('src') ?? ''
    return preload.decode()
  }).catch(() => {})
}

/**
 * Starts fetching a page so a later navigation to it can skip the network wait, and with
 * `mainImage` its main picture too, for a page the visitor is about to open.
 */
export const prefetch = (href: string | URL, { mainImage = false } = {}): void => {
  if (constrainedConnection()) return
  const url = new URL(href, location.href)
  if (pageKey(url) === pageKey(location.href)) return
  const key = cacheKey(url)
  const hit = cache.get(key)
  if (hit && Date.now() - hit.at < TTL_MS) {
    if (mainImage && !hit.mainImage) {
      hit.mainImage = true
      preloadMainImage(hit.page)
    }
    return
  }

  const page = fetchPage(url)
  page.catch(() => {
    if (cache.get(key)?.page === page) cache.delete(key)
  })
  if (mainImage) preloadMainImage(page)
  cache.delete(key)
  cache.set(key, { at: Date.now(), page, mainImage })
  if (cache.size > MAX_ENTRIES) cache.delete(cache.keys().next().value!)
}

/** Hands out a fresh prefetched page once; the next visit to the same URL fetches again. */
export const takePrefetched = (url: URL): Promise<Page> | undefined => {
  const key = cacheKey(url)
  const hit = cache.get(key)
  cache.delete(key)
  return hit && Date.now() - hit.at < TTL_MS ? hit.page : undefined
}

export const clearPrefetchCache = (): void => {
  cache.clear()
}

const prefetchable = (target: EventTarget | null): HTMLAnchorElement | null => {
  const link = linkFrom(target)
  return link && isMorphableLink(link) && !link.closest('[data-prefetch="false"]') ? link : null
}

let viewportObserver: IntersectionObserver | undefined
const observed = new WeakSet<Element>()

/** Links marked data-prefetch="visible" are fetched during idle time once they scroll into view. */
export const observeViewportLinks = (): void => {
  if (!('IntersectionObserver' in window) || constrainedConnection()) return
  viewportObserver ??= new IntersectionObserver((entries) => {
    for (const entry of entries) {
      if (!entry.isIntersecting) continue
      viewportObserver!.unobserve(entry.target)
      const link = entry.target as HTMLAnchorElement
      onIdle(() => link.isConnected && prefetch(link.href))
    }
  })
  for (const link of document.querySelectorAll<HTMLAnchorElement>('a[href][data-prefetch="visible"]')) {
    if (observed.has(link) || !isMorphableLink(link)) continue
    observed.add(link)
    viewportObserver.observe(link)
  }
}

export const startPrefetching = (): void => {
  let hoverTimer: number | undefined
  const passive = { capture: true, passive: true }

  document.addEventListener('mouseover', (event) => {
    const link = prefetchable(event.target)
    if (!link || (event.relatedTarget instanceof Node && link.contains(event.relatedTarget))) return
    clearTimeout(hoverTimer)
    hoverTimer = window.setTimeout(() => prefetch(link.href, { mainImage: true }), HOVER_DELAY_MS)
  }, passive)

  document.addEventListener('mouseout', (event) => {
    const link = linkFrom(event.target)
    if (link && !(event.relatedTarget instanceof Node && link.contains(event.relatedTarget))) clearTimeout(hoverTimer)
  }, passive)

  // No hover on touch screens, but touchstart comes ~100ms before the click.
  document.addEventListener('touchstart', (event) => {
    const link = prefetchable(event.target)
    if (link) prefetch(link.href, { mainImage: true })
  }, passive)

  // Keyboard users tabbing onto a link are likely to press Enter next.
  document.addEventListener('focusin', (event) => {
    const link = prefetchable(event.target)
    if (link) prefetch(link.href, { mainImage: true })
  })

  observeViewportLinks()
}
