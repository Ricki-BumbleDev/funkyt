import { loaders } from './islands'
import { onIdle } from './urls'

const requested = new Set<string>()
const observers = new Map<string, IntersectionObserver>()

const load = (tag: string): void => {
  if (requested.has(tag)) return
  requested.add(tag)
  observers.get(tag)?.disconnect()
  loaders[tag]?.().catch((error) => console.error(`[funkyt] loading <${tag}> failed`, error))
}

const observer = (tag: string): IntersectionObserver => {
  const existing = observers.get(tag)
  if (existing) return existing
  const created = new IntersectionObserver(
    (entries) => {
      if (entries.some((entry) => entry.isIntersecting)) load(tag)
    },
    { rootMargin: '200px' },
  )
  observers.set(tag, created)
  return created
}

const oncePageLoaded = (fn: () => void): void => {
  if (document.readyState === 'complete') fn()
  else addEventListener('load', fn, { once: true })
}

/**
 * Loads the module of each element on the page once its tag appears. data-load="visible" waits
 * until one of them is about to scroll into view, data-load="idle" until the page has loaded and the
 * browser has time.
 */
export const loadElements = (): void => {
  const pending = Object.keys(loaders).filter((tag) => !requested.has(tag))
  pending.forEach((tag) =>
    document.querySelectorAll(tag).forEach((el) => {
      const when = el.getAttribute('data-load')
      if (when === 'visible') observer(tag).observe(el)
      else if (when === 'idle') oncePageLoaded(() => onIdle(() => load(tag)))
      else load(tag)
    }),
  )
}
