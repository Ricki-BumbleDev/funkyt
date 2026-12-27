import { Idiomorph } from './idiomorph.js'
import { loadElements } from './elements'
import { isTranslation, updateHead } from './head'
import { Island } from './island'
import { clearPrefetchCache, fetchPage, observeViewportLinks, takePrefetched, type Page } from './prefetch'
import { finishProgress, startProgress } from './progress'
import { isMorphableLink, isPlainClick, linkFrom, pageKey } from './urls'

type Scroll = 'auto' | 'preserve' | { x: number; y: number }

export type VisitOptions = {
  /** Defaults to push, replace when the URL does not change. */
  history?: 'push' | 'replace' | 'none'
  /**
   * Defaults to 'auto' (top of the page or the URL's #fragment) for new pages, 'preserve' for the
   * same page, also in another language.
   */
  scroll?: Scroll
  keepFocusedValue?: boolean
  /** Use a fresh prefetched response if there is one (default true). */
  useCache?: boolean
}

type HistoryState = {
  morph: true
  scroll?: { x: number; y: number }
}

let renderedKey = pageKey(location.href)
let inflight: AbortController | undefined
let latest: Promise<boolean> = Promise.resolve(true)

// The pages never contain these: they belong to the client, and morphs keep them.
const clientAttributes = new Set(['data-state'])

const assetVersion = (doc: Document): string | undefined =>
  doc.querySelector<HTMLMetaElement>('meta[name="asset-version"]')?.content

const render = (doc: Document, keepFocusedValue: boolean): void => {
  updateHead(doc)
  Idiomorph.morph(document.body, doc.body, {
    morphStyle: 'outerHTML',
    ignoreActiveValue: keepFocusedValue,
    restoreFocus: true,
    callbacks: {
      beforeNodeMorphed: (node, next) => !(node instanceof Island && next instanceof Element) || node.beforeMorph(next),
      beforeAttributeUpdated: (name) => !clientAttributes.has(name),
    },
  })
  // A popover stays open through a morph, like the menu whose link led here.
  for (const popover of document.body.querySelectorAll<HTMLElement>(':popover-open')) popover.hidePopover()
  loadElements()
  observeViewportLinks()
}

// A new page starts where it should, also on a site with scroll-behavior: smooth.
const jumpTo = ({ x, y }: { x: number; y: number }): void => window.scrollTo({ left: x, top: y, behavior: 'instant' })

const jumpToFragment = (hash: string): void => {
  const target = hash && document.getElementById(decodeURIComponent(hash.slice(1)))
  if (target) target.scrollIntoView({ behavior: 'instant' })
  else jumpTo({ x: 0, y: 0 })
}

const rememberScroll = (): void => {
  const state: HistoryState = { ...(history.state as HistoryState | null), morph: true, scroll: { x: scrollX, y: scrollY } }
  history.replaceState(state, '')
}

const perform = async (url: URL, options: VisitOptions): Promise<boolean> => {
  inflight?.abort()
  const controller = new AbortController()
  inflight = controller
  if (options.history !== 'none') rememberScroll()
  startProgress()

  let page: Page
  try {
    const load = () => fetchPage(url, controller.signal)
    const prefetched = options.useCache !== false ? takePrefetched(url) : undefined
    page = prefetched ? await prefetched.catch(load) : await load()
  } catch {
    // Superseded visits settle together with the visit that replaced them, canceled ones with false.
    if (controller.signal.aborted) return latest
    finishProgress()
    location.assign(url)
    return false
  }
  if (controller.signal.aborted) return latest
  inflight = undefined
  finishProgress()

  if (page.html === null) {
    location.assign(page.url)
    return false
  }

  const doc = new DOMParser().parseFromString(page.html, 'text/html')
  if (assetVersion(doc) !== assetVersion(document)) {
    // A new build was deployed: load the page for real instead of mixing old JS with new HTML.
    location.assign(page.url)
    return false
  }

  const target = new URL(page.url)
  target.hash = url.hash
  const samePage = pageKey(target) === renderedKey
  const scroll = options.scroll ?? (samePage || isTranslation(target) ? 'preserve' : 'auto')
  const mode = options.history ?? (samePage ? 'replace' : 'push')
  const state: HistoryState = { morph: true }
  if (mode === 'push') history.pushState(state, '', target)
  else if (mode === 'replace') history.replaceState(state, '', target)

  render(doc, options.keepFocusedValue ?? false)
  renderedKey = pageKey(location.href)

  if (typeof scroll === 'object') jumpTo(scroll)
  else if (scroll === 'auto') jumpToFragment(target.hash)
  rememberScroll()
  return true
}

/**
 * Fetches a page and morphs it into the current document; resolves to whether it did. A newer
 * visit cancels older ones, which then settle with it.
 */
export const visit = (href: string | URL, options: VisitOptions = {}): Promise<boolean> => {
  const run = perform(new URL(href, location.href), options)
  latest = run
  return run
}

const cancelVisit = (): void => {
  if (!inflight) return
  inflight.abort()
  inflight = undefined
  latest = Promise.resolve(false)
  finishProgress()
}

/** Renders the current page again, as it is now. */
export const refresh = (): Promise<boolean> => {
  clearPrefetchCache()
  return visit(location.href, { history: 'replace', scroll: 'preserve', keepFocusedValue: true, useCache: false })
}

let scrollTimer: number | undefined

const onPopState = (event: PopStateEvent): void => {
  clearTimeout(scrollTimer)
  // Only the fragment changed: the browser already jumped to the anchor. A page still loading
  // would replace the one the visitor has just chosen to stay on.
  if (pageKey(location.href) === renderedKey) return cancelVisit()
  const state = event.state as HistoryState | null
  void visit(location.href, { history: 'none', scroll: state?.scroll ?? 'auto' })
}

const onClick = (event: MouseEvent): void => {
  if (event.defaultPrevented || !isPlainClick(event)) return
  const link = linkFrom(event.target)
  if (!link || !isMorphableLink(link)) return
  event.preventDefault()
  void visit(link.href)
}

export const startNavigation = (): void => {
  history.scrollRestoration = 'manual'
  const state = history.state as HistoryState | null
  history.replaceState({ ...state, morph: true }, '')
  if (state?.scroll) jumpTo(state.scroll)

  // On window, so it runs after the elements' own listeners, which can take over with
  // event.preventDefault().
  window.addEventListener('click', onClick)
  window.addEventListener('popstate', onPopState)
  window.addEventListener('pagehide', rememberScroll)
  window.addEventListener('scroll', () => {
    clearTimeout(scrollTimer)
    scrollTimer = window.setTimeout(rememberScroll, 150)
  }, { passive: true })
}
