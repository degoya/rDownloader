/**
 * A mounted list whose length or container changes (RD-1650-14): what is on screen is drawn
 * without anybody scrolling. The layout is `stubListLayout`'s, rows are 40 px high.
 */
import { fireEvent, render } from '@testing-library/vue'
import { afterEach, describe, expect, it, vi } from 'vitest'
import type { Component } from 'vue'

import { renderedKeys, stubListLayout } from '@/test/listLayout'

import VirtualRowList from './VirtualRowList.vue'

const ROW = 40
const rows = (count: number) => Array.from({ length: count }, (_, index) => ({ key: `row-${index}`, size: ROW }))

function mount(count: number) {
  const result = render(VirtualRowList as Component, { props: { rows: rows(count), label: 'Rows' } })
  return {
    ...result,
    viewport: result.container.firstElementChild as HTMLElement,
    grow: (next: number) => result.rerender({ rows: rows(next) })
  }
}

afterEach(() => {
  vi.restoreAllMocks()
  vi.unstubAllGlobals()
})

describe('VirtualRowList when its length or height changes', () => {
  it('fills the visible area after growing from 5 to 200 rows, without a scroll', async () => {
    const layout = stubListLayout(800)
    const { container, grow } = mount(5)
    await layout.layOut()
    expect(renderedKeys(container)).toHaveLength(5)

    await grow(200)
    await layout.layOut()
    // 800 px hold twenty rows; the window starts at the top.
    expect(renderedKeys(container)[0]).toBe('row-0')
    expect(renderedKeys(container)).toContain('row-19')
    expect(renderedKeys(container).length).toBeLessThan(60)
  })

  it('draws every row after shrinking to a short list, and starts at the top when it grows again', async () => {
    const layout = stubListLayout(800)
    const { container, viewport, grow } = mount(200)
    await layout.layOut()
    viewport.scrollTop = 6000
    await fireEvent.scroll(viewport)
    expect(renderedKeys(container)).toContain('row-150')

    await grow(5)
    // A list without a scroll viewport stands at its top; no scroll event says so.
    viewport.scrollTop = 0
    await layout.layOut()
    expect(renderedKeys(container)).toEqual(rows(5).map(row => row.key))
    const list = container.querySelector<HTMLElement>('[role="list"]')
    expect([list?.style.paddingTop, list?.style.paddingBottom]).toEqual(['0px', '0px'])

    await grow(200)
    await layout.layOut()
    expect(renderedKeys(container)[0]).toBe('row-0')
    expect(renderedKeys(container)).toContain('row-19')
  })

  it('follows its container when that gets higher or lower, without a window resize', async () => {
    const layout = stubListLayout(400)
    const { container } = mount(200)
    await layout.layOut()
    expect(renderedKeys(container)).not.toContain('row-29')

    await layout.layOut(1200)
    expect(renderedKeys(container)).toContain('row-29')

    await layout.layOut(400)
    expect(renderedKeys(container)).not.toContain('row-29')
  })

  it('stops watching its container once it is gone', async () => {
    const layout = stubListLayout(400)
    const { viewport, unmount } = mount(200)
    await layout.layOut()
    unmount()
    const read = vi.spyOn(viewport, 'scrollTop', 'get')
    await layout.layOut(1200)
    expect(read).not.toHaveBeenCalled()
  })
})
