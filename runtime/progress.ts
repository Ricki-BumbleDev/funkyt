const SHOW_AFTER_MS = 150

let bar: HTMLDivElement | undefined
let showTimer: number | undefined
let resetTimer: number | undefined

// A popover, so it is drawn above an open menu, which no z-index reaches. Outside <body>, so
// morphs never touch it. funkyt.css styles it.
const createBar = () => {
  const el = document.createElement('div')
  el.className = 'funkyt-progress'
  el.popover = 'manual'
  el.setAttribute('aria-hidden', 'true')
  document.documentElement.append(el)
  return el
}

/** Shows the bar only if the navigation takes long enough to be noticed. */
export const startProgress = (): void => {
  clearTimeout(showTimer)
  clearTimeout(resetTimer)
  showTimer = window.setTimeout(() => {
    const el = (bar ??= createBar())
    // shown again, it goes above whatever opened since
    if (el.matches(':popover-open')) el.hidePopover()
    el.showPopover()
    el.dataset.state = ''
    void el.offsetWidth // restart the transition from zero
    el.dataset.state = 'loading'
  }, SHOW_AFTER_MS)
}

export const finishProgress = (): void => {
  clearTimeout(showTimer)
  if (bar?.dataset.state !== 'loading') return
  const el = bar
  el.dataset.state = 'done'
  resetTimer = window.setTimeout(() => {
    el.dataset.state = 'fading'
    resetTimer = window.setTimeout(() => {
      el.dataset.state = ''
      el.hidePopover()
    }, 300)
  }, 200)
}
