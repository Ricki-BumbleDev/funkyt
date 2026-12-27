/**
 * A custom element that adds behavior to the markup the site rendered inside it. The page holds
 * every state the element can show; the element switches between them with `data-state`, which
 * morphs leave alone.
 */
export abstract class Island extends HTMLElement {
  #connection = new AbortController()

  /** Aborts when the element leaves the document: listeners added with it go away with it. */
  protected get signal(): AbortSignal {
    return this.#connection.signal
  }

  get state(): string | undefined {
    return this.dataset.state
  }

  set state(state: string | undefined) {
    if (state) this.dataset.state = state
    else delete this.dataset.state
  }

  connectedCallback() {
    this.#connection = new AbortController()
    this.connected()
  }

  disconnectedCallback() {
    this.#connection.abort()
  }

  /** Sets the element up, each time it enters the document. */
  protected abstract connected(): void

  /** Runs before a morph brings in the new markup of the element; false keeps the element as it is. */
  beforeMorph(_next: Element): boolean {
    return true
  }
}
