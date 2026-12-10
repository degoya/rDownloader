/**
 * RD-1560-24: the LinkGrabber lists are connected app-wide, and every `collector.changed` burst
 * read packages, links and NZB imports — in a hidden tab and on every other view too, where the
 * layout needs the package count alone. There the reads are spaced; the lists are shallow.
 */
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { apiClientMock, eventStreamMock } from '@/test/mocks'
import { effectScope, isReactive } from 'vue'

const get = vi.fn()
vi.mock('@/api/client', () => apiClientMock({ GET: (...args: unknown[]) => get(...args) }))
const handlers: Record<string, (event: MessageEvent) => void> = {}
vi.mock('@/composables/useEventStream', () => eventStreamMock({
  subscribeEvents: (registered: Record<string, (event: MessageEvent) => void>) => {
    Object.assign(handlers, registered)
    return () => {}
  }
}))
vi.mock('@/composables/useNotifications', () => ({ useNotifications: () => ({ notify: vi.fn() }) }))

const { RELAXED_SPACING_MS, useCollectorStore } = await import('./collector')

const reads = () => get.mock.calls.filter(call => call[0] === '/api/v1/collector/packages').length
const changed = () => handlers['collector.changed']?.(new MessageEvent('collector.changed', { data: '{}' }))

function setVisibility(state: DocumentVisibilityState): void {
  Object.defineProperty(document, 'visibilityState', { configurable: true, get: () => state })
}

/** One event every half second for `ms`. */
async function burst(ms: number): Promise<void> {
  for (let at = 0; at < ms; at += 500) {
    changed()
    await vi.advanceTimersByTimeAsync(500)
  }
}

describe('collector store: spaced reads', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
    vi.useFakeTimers()
    get.mockReset()
    get.mockResolvedValue({ data: [] })
    useCollectorStore().connectEvents()
  })
  afterEach(() => {
    useCollectorStore().disconnectEvents()
    setVisibility('visible')
    vi.useRealTimers()
  })

  it('holds both lists shallow: no row is made a reactive proxy', async () => {
    get.mockImplementation(async (path: string) => ({ data: path.startsWith('/api/v1/collector/') ? [{ id: 'row' }] : [] }))
    const store = useCollectorStore()
    await store.refresh()
    expect(store.packages).toHaveLength(1)
    expect(isReactive(store.packages[0])).toBe(false)
    expect(isReactive(store.candidates[0])).toBe(false)
  })

  it('reads at most once per five seconds in a hidden tab, even with the LinkGrabber open', async () => {
    const scope = effectScope()
    scope.run(() => useCollectorStore().followClosely())
    setVisibility('hidden')

    await burst(12_000)

    expect(RELAXED_SPACING_MS).toBe(5_000)
    // Twelve seconds of events: the first read, one after five seconds, one after ten.
    expect(reads()).toBe(3)
    scope.stop()
  })

  it('spaces the reads outside the LinkGrabber in a shown tab, too', async () => {
    await burst(4_000)
    expect(reads()).toBe(1)
  })

  it('reads every burst while the LinkGrabber is on screen', async () => {
    const scope = effectScope()
    scope.run(() => useCollectorStore().followClosely())

    await burst(4_000)

    expect(reads()).toBeGreaterThan(3)
    scope.stop()
  })

  it('makes the owed read once the LinkGrabber is opened', async () => {
    changed()
    await vi.advanceTimersByTimeAsync(500)
    changed()
    await vi.advanceTimersByTimeAsync(500)
    expect(reads()).toBe(1)

    const scope = effectScope()
    scope.run(() => useCollectorStore().followClosely())
    await vi.advanceTimersByTimeAsync(500)

    expect(reads()).toBe(2)
    scope.stop()
  })
})
