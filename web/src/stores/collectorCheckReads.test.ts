/**
 * RD-1630-01: every link of an online check raises its own `collector.changed`, and an open
 * LinkGrabber answered with a read of the whole list after each debounce. Counted here against a
 * service that checks ten links a second and lists each as it stands.
 */
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { effectScope, type EffectScope } from 'vue'
import { apiClientMock, eventStreamMock } from '@/test/mocks'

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

const { useCollectorStore } = await import('./collector')

const LINK_LIST = '/api/v1/collector/candidates'
/** One link every 100 ms. */
const PACE_MS = 100

/** The service's own list: what a read answers at this moment. */
let service: { id: string, state: string }[] = []
/** How long the service takes to answer a read of the links. */
let answerMs = 0
let reads = 0
let inFlight = 0
let mostInFlight = 0
let view: EffectScope

const shownOnline = () => useCollectorStore().candidates.filter(link => link.state === 'online').length

function start(links: number): void {
  service = Array.from({ length: links }, (_, index) => ({ id: `link-${index}`, state: 'checking' }))
}

/** Records the links from `from` up to `to` as online, each with the event the service sends. */
async function check(from: number, to: number, each?: () => void): Promise<void> {
  for (let index = from; index < to; index += 1) {
    await vi.advanceTimersByTimeAsync(PACE_MS)
    service[index]!.state = 'online'
    const data = JSON.stringify({ payload: { candidate_id: `link-${index}`, state: 'online' } })
    handlers['collector.changed']?.(new MessageEvent('collector.changed', { data }))
    each?.()
  }
}

describe('collector store: reads during an online check', () => {
  beforeEach(async () => {
    setActivePinia(createPinia())
    vi.useFakeTimers()
    answerMs = 0
    inFlight = 0
    mostInFlight = 0
    get.mockReset()
    get.mockImplementation(async (path: string) => {
      if (path !== LINK_LIST) return { data: [] }
      reads += 1
      inFlight += 1
      mostInFlight = Math.max(mostInFlight, inFlight)
      const data = service.map(link => ({ ...link }))
      if (answerMs) await new Promise(resolve => { setTimeout(resolve, answerMs) })
      inFlight -= 1
      return { data }
    })
    view = effectScope()
    view.run(() => useCollectorStore().followClosely())
    useCollectorStore().connectEvents()
  })
  afterEach(() => {
    view.stop()
    useCollectorStore().disconnectEvents()
    vi.useRealTimers()
  })

  it('reads a list of a thousand links at most every two seconds or so, and stays live', async () => {
    start(1_000)
    await useCollectorStore().refresh()
    reads = 0

    let behind = 0
    await check(0, 1_000, () => {
      behind = Math.max(behind, service.filter(link => link.state === 'online').length - shownOnline())
    })
    await vi.advanceTimersByTimeAsync(5_000)

    // A hundred seconds of checking.
    expect(reads).toBeLessThanOrEqual(51)
    // Ten links a second: never more than two and a half seconds behind.
    expect(behind).toBeLessThanOrEqual(25)
    expect(shownOnline()).toBe(1_000)
  })

  it('shows the end of a long check at once, not after the spacing', async () => {
    start(1_000)
    await useCollectorStore().refresh()

    await check(0, 1_000)
    await vi.advanceTimersByTimeAsync(300)

    expect(shownOnline()).toBe(1_000)
  })

  it('never reads twice at a time, and reads once more for what changed during a read', async () => {
    answerMs = 1_500
    start(1_000)
    const first = useCollectorStore().refresh()
    await vi.advanceTimersByTimeAsync(answerMs)
    await first

    await check(0, 1_000)
    await vi.advanceTimersByTimeAsync(5_000)

    expect(mostInFlight).toBe(1)
    expect(shownOnline()).toBe(1_000)
  })

  it('follows a short list as closely as ever', async () => {
    start(100)
    await useCollectorStore().refresh()
    reads = 0

    await check(0, 100)
    await vi.advanceTimersByTimeAsync(300)

    // Ten seconds of checking: one read per debounce.
    expect(reads).toBeGreaterThanOrEqual(25)
    expect(shownOnline()).toBe(100)
  })
})
