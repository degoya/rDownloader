/**
 * A layout for the long lists (`VirtualRowList`), which jsdom does not have (RD-1650-14).
 *
 * jsdom measures everything as zero and knows no `ResizeObserver`, so a list there never learns
 * how high it is. This stands in for the browser: a list that shows all its rows is as high as
 * they are, a windowed one as high as its container, and `layOut()` reports each observed element
 * whose height changed, as the browser does once per frame. It fires no scroll event, because the
 * browser fires none for a list that only grew.
 */
import { nextTick } from 'vue'
import { vi } from 'vitest'

/** Height of a row that is drawn before the list is windowed. */
const ROW_HEIGHT = 44

export interface ListLayout {
  /** One frame: tells the observers what changed and lets Vue draw. `container` is a new height. */
  layOut: (container?: number) => Promise<void>
}

/** Installs the layout; `vi.restoreAllMocks()` and `vi.unstubAllGlobals()` take it away again. */
export function stubListLayout(container: number): ListLayout {
  let height = container
  const observers = new Set<{ callback: () => void, seen: Map<Element, number> }>()

  vi.spyOn(Element.prototype, 'clientHeight', 'get').mockImplementation(function (this: Element) {
    const list = this.querySelector(':scope > [role="list"]')
    if (!list) return 0
    return this.classList.contains('overflow-y-auto') ? height : list.childElementCount * ROW_HEIGHT
  })
  vi.stubGlobal('ResizeObserver', class {
    private readonly entry: { callback: () => void, seen: Map<Element, number> }
    constructor(callback: () => void) {
      this.entry = { callback, seen: new Map() }
      observers.add(this.entry)
    }

    observe(element: Element): void { this.entry.seen.set(element, -1) }
    unobserve(element: Element): void { this.entry.seen.delete(element) }
    disconnect(): void {
      this.entry.seen.clear()
      observers.delete(this.entry)
    }
  })

  return {
    async layOut(next = height) {
      height = next
      await nextTick()
      for (const { callback, seen } of observers) {
        let changed = false
        for (const [element, last] of seen) {
          if (element.clientHeight === last) continue
          seen.set(element, element.clientHeight)
          changed = true
        }
        if (changed) callback()
      }
      await nextTick()
    }
  }
}

/** The keys of the rows in the document, in order. */
export function renderedKeys(container: Element): string[] {
  return [...container.querySelectorAll('[data-row-key]')].map(node => node.getAttribute('data-row-key') ?? '')
}
