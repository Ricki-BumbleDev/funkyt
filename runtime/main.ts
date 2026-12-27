import { loadElements } from './elements'
import { rememberLanguage } from './head'
// through the module elements import as funkyt, which then lands in this chunk instead of one of its own
import { refresh } from './index'
import { startNavigation } from './navigation'
import { startPrefetching } from './prefetch'
import 'funkyt:styles'

const meta = (name: string): string | undefined =>
  document.querySelector<HTMLMetaElement>(`meta[name="${name}"]`)?.content

rememberLanguage()
startNavigation()
startPrefetching()
loadElements()

// funkyt dev: a changed page morphs in place, changed styles are swapped, changed scripts reload.
const events = meta('funkyt-events')
if (events) {
  const source = new EventSource(events)
  let lost = false
  source.addEventListener('error', () => {
    lost = true
  })
  source.addEventListener('open', () => {
    if (lost) void refresh()
    lost = false
  })
  source.addEventListener('refresh', () => void refresh())
  source.addEventListener('reload', () => location.reload())
  source.addEventListener('css', () => {
    for (const link of document.querySelectorAll<HTMLLinkElement>('link[rel="stylesheet"][href^="/assets/"]')) {
      const url = new URL(link.href)
      url.searchParams.set('v', String(Date.now()))
      link.setAttribute('href', url.pathname + url.search)
    }
  })
}
