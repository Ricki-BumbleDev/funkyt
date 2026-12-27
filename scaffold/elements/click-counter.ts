import { Island } from 'funkyt'

/** Counts the clicks on its button. The page renders the first label; this one is English only. */
class ClickCounter extends Island {
  #count = 0

  protected connected(): void {
    const button = this.querySelector('button')
    button?.addEventListener('click', () => {
      this.#count += 1
      button.textContent = `Clicked ${this.#count} ${this.#count === 1 ? 'time' : 'times'}`
    }, { signal: this.signal })
  }
}

customElements.define('click-counter', ClickCounter)
