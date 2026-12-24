import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { apiClientMock, eventStreamMock } from '@/test/mocks'
import { settle } from '@/test/mount'

const get = vi.fn()
const post = vi.fn()
vi.mock('@/api/client', () => apiClientMock({
  GET: (...args: unknown[]) => get(...args),
  POST: (...args: unknown[]) => post(...args),
  responseError: () => 'failed'
}))
const handlers: Record<string, (event: MessageEvent) => void> = {}
vi.mock('@/composables/useEventStream', () => eventStreamMock({
  subscribeEvents: (registered: Record<string, (event: MessageEvent) => void>) => {
    Object.assign(handlers, registered)
    return () => {}
  }
}))

const { useTransfersStore } = await import('./transfers')

/** The service: `count` files, of which the first is at work. */
let rows: Record<string, unknown>[] = []
/** When the whole queue was asked for. */
let asked: number[] = []

function list(count: number): void {
  rows = Array.from({ length: count }, (_, index) => ({
    id: `f${index}`,
    package_id: 'pkg-1',
    file_name: `${index}.bin`,
    state: index === 0 ? 'downloading' : 'queued',
    committed_bytes: '0',
    total_bytes: '1000'
  }))
}

function change(index: number, facts: Record<string, unknown>): void {
  rows = rows.map((row, at) => at === index ? { ...row, ...facts } : row)
}

function answer(path: string): { data: unknown } {
  if (path === '/api/v1/downloads') {
    asked.push(Date.now())
    return { data: rows }
  }
  if (path === '/api/v1/packages') return { data: [{ id: 'pkg-1', name: 'Release', state: 'active', postprocess: null }] }
  const progress = rows.filter(row => row.state === 'downloading')
    .map(row => ({ id: row.id, state: row.state, committed_bytes: row.committed_bytes, total_bytes: row.total_bytes }))
  return { data: { bytes_per_second: 0, downloads: [], progress, waiting_for_host: [], usenet_servers: [] } }
}

function emit(name: string, id: string): void {
  handlers[name]?.(new MessageEvent(name, { data: JSON.stringify({ payload: { download_id: id } }) }))
}

/** One small file after the other is finished, ten a second. */
async function finishFiles(count: number): Promise<void> {
  for (let index = 1; index <= count; index += 1) {
    change(index, { state: 'completed', committed_bytes: '1000' })
    emit('download.state', `f${index}`)
    await vi.advanceTimersByTimeAsync(100)
  }
}

describe('transfers store: how often a long queue is read', () => {
  let store: ReturnType<typeof useTransfersStore>

  /** The store of a queue of `count` files, read once at the start. */
  async function following(count: number): Promise<void> {
    list(count)
    store = useTransfersStore()
    await store.refresh()
    store.connectEvents()
  }

  beforeEach(() => {
    setActivePinia(createPinia())
    vi.useFakeTimers()
    asked = []
    get.mockReset()
    get.mockImplementation(async (path: string) => answer(path))
    post.mockReset()
  })

  afterEach(() => {
    store.disconnectEvents()
    vi.useRealTimers()
  })

  it('leaves two seconds between two reads of 5000 files, and reads the last state', async () => {
    await following(5_000)
    expect(asked, 'the first load does not wait').toHaveLength(1)

    await finishFiles(100)
    await vi.advanceTimersByTimeAsync(3_000)

    const gaps = asked.slice(1).map((at, index) => at - asked[index]!)
    expect(gaps.length).toBeGreaterThanOrEqual(4)
    expect(Math.min(...gaps)).toBeGreaterThanOrEqual(2_000)
    expect(store.downloads[100]?.state, 'the last of the burst').toBe('completed')

    const reads = asked.length
    await vi.advanceTimersByTimeAsync(10_000)
    expect(asked, 'nothing is owed any more').toHaveLength(reads)
  })

  it('reads at once after a quiet time', async () => {
    await following(5_000)
    await vi.advanceTimersByTimeAsync(2_000)
    await finishFiles(1)
    await vi.advanceTimersByTimeAsync(300)
    expect(store.downloads[1]?.state).toBe('completed')
  })

  it('keeps the bytes of the running file moving while the list waits', async () => {
    await following(5_000)
    emit('download.state', 'f1')
    change(0, { committed_bytes: '700' })
    emit('download.progress', 'f0')
    await vi.advanceTimersByTimeAsync(400)

    expect(asked).toHaveLength(1)
    expect(store.downloads[0]?.committed_bytes).toBe('700')
    await vi.advanceTimersByTimeAsync(2_000)
    expect(asked, 'the list is still read').toHaveLength(2)
  })

  it('shows what a person did without waiting', async () => {
    await following(5_000)
    await finishFiles(1)
    post.mockImplementation(async () => {
      change(0, { state: 'paused' })
      return { data: { message: '' } }
    })

    void store.control('f0', 'pause')
    await settle()

    expect(store.downloads[0]?.state).toBe('paused')
    expect(store.downloads[1]?.state).toBe('completed')
  })

  it('reads a short list as often as before', async () => {
    await following(200)
    await finishFiles(20)
    await vi.advanceTimersByTimeAsync(400)
    const gaps = asked.slice(1).map((at, index) => at - asked[index]!)
    expect(Math.max(...gaps)).toBeLessThanOrEqual(500)
  })

  it('does not wait after a read that failed', async () => {
    await following(5_000)
    get.mockImplementation(async () => ({ error: {} }))
    await store.refresh()
    get.mockImplementation(async (path: string) => answer(path))
    await finishFiles(1)
    await vi.advanceTimersByTimeAsync(300)
    expect(store.error).toBeNull()
    expect(store.downloads[1]?.state).toBe('completed')
  })
})
