import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { apiClientMock } from '@/test/mocks'

import { api } from '@/api/client'

import { useTransfersStore } from './transfers'

vi.mock('@/api/client', () => apiClientMock({ responseError: vi.fn(() => 'failed'), resultMessage: vi.fn(() => 'done') }))

const PACKAGE = { id: 'pkg-1', name: 'Release', state: 'active', postprocess: null }

function file(id: string, state: string, committed: string, total: string | null): unknown {
  return { id, package_id: 'pkg-1', state, committed_bytes: committed, total_bytes: total }
}

/** Answers each endpoint the store's `refresh()` reads, so one test can shape all three. */
function serve(downloads: unknown[], rates: unknown): void {
  vi.mocked(api.GET).mockImplementation((path: string) => {
    if (path === '/api/v1/downloads') return Promise.resolve({ data: downloads }) as never
    if (path === '/api/v1/packages') return Promise.resolve({ data: [PACKAGE] }) as never
    if (path === '/api/v1/downloads/rates') return Promise.resolve({ data: rates }) as never
    return Promise.resolve({ data: [] }) as never
  })
}

/**
 * The rate and the remaining time are measured by the service, not in the browser. These check
 * that the store takes those figures unchanged and keeps the estimate's blanks blank.
 */
describe('transfers store: rates and remaining time from the server', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
    vi.mocked(api.GET).mockReset()
  })

  it('takes the per-file and queue figures the service measured', async () => {
    serve([file('a', 'downloading', '500', '1000')], {
      bytes_per_second: 250,
      transferring_remaining_bytes: '500',
      eta_seconds: 2,
      downloads: [{ id: 'a', bytes_per_second: 250, eta_seconds: 2 }]
    })
    const store = useTransfersStore()

    await store.refresh()

    expect(store.downloadRates).toEqual({ a: 250 })
    expect(store.downloadEtas).toEqual({ a: 2 })
    expect(store.globalRate).toBe(250)
    expect(store.queueEta).toBe(2)
  })

  /** No rate, no estimate: the entry carries a rate of zero and no `eta_seconds` at all. */
  it('leaves an entry without an estimate out of the estimate map', async () => {
    serve([file('a', 'downloading', '500', null)], {
      bytes_per_second: 250,
      transferring_remaining_bytes: null,
      eta_seconds: null,
      downloads: [{ id: 'a', bytes_per_second: 250, eta_seconds: null }]
    })
    const store = useTransfersStore()

    await store.refresh()

    expect(store.downloadRates).toEqual({ a: 250 })
    expect(store.downloadEtas).toEqual({})
    expect(store.queueEta).toBeNull()
  })

  /** One bad read must not blank a display that was right a moment ago. */
  it('keeps the last known figures when the rates read comes back unusable', async () => {
    serve([file('a', 'downloading', '500', '1000')], {
      bytes_per_second: 250,
      transferring_remaining_bytes: '500',
      eta_seconds: 2,
      downloads: [{ id: 'a', bytes_per_second: 250, eta_seconds: 2 }]
    })
    const store = useTransfersStore()
    await store.refresh()

    serve([file('a', 'downloading', '600', '1000')], undefined)
    await store.refresh()

    expect(store.downloadRates).toEqual({ a: 250 })
    expect(store.queueEta).toBe(2)
  })

  it('estimates a package from its own rate and what its files still have to fetch', async () => {
    serve(
      [file('a', 'downloading', '500', '1000'), file('b', 'queued', '0', '1000')],
      {
        bytes_per_second: 250,
        transferring_remaining_bytes: '1500',
        eta_seconds: 6,
        downloads: [{ id: 'a', bytes_per_second: 250, eta_seconds: 2 }]
      }
    )
    const store = useTransfersStore()

    await store.refresh()

    expect(store.packageRates['pkg-1']).toBe(250)
    expect(store.packageEtas['pkg-1']).toBe(6)
  })

  /** A file of unknown size would turn the sum into a lower bound; that is not an estimate. */
  it('gives a package no estimate while one of its files has no known size', async () => {
    serve(
      [file('a', 'downloading', '500', '1000'), file('b', 'queued', '0', null)],
      {
        bytes_per_second: 250,
        transferring_remaining_bytes: null,
        eta_seconds: null,
        downloads: [{ id: 'a', bytes_per_second: 250, eta_seconds: 2 }]
      }
    )
    const store = useTransfersStore()

    await store.refresh()

    expect(store.packageEtas['pkg-1']).toBeNull()
  })

  /** Paused work is not moving, so the package has no rate and therefore no estimate. */
  it('gives a paused package no estimate', async () => {
    serve([file('a', 'paused', '500', '1000')], {
      bytes_per_second: 0,
      transferring_remaining_bytes: '0',
      eta_seconds: null,
      downloads: []
    })
    const store = useTransfersStore()

    await store.refresh()

    expect(store.packageRates['pkg-1']).toBe(0)
    expect(store.packageEtas['pkg-1']).toBeNull()
    expect(store.queueEta).toBeNull()
  })

  /** RD-1130-02: the queued files held back for their host, and the next read's answer replaces them. */
  it('takes the files waiting for their host and drops them once none waits', async () => {
    const rates = { bytes_per_second: 0, transferring_remaining_bytes: null, eta_seconds: null, downloads: [] }
    serve([file('b', 'queued', '0', null)], { ...rates, waiting_for_host: [{ id: 'b', host: 'cdn.example.test' }] })
    const store = useTransfersStore()
    await store.refresh()
    expect(store.downloadHostWaits).toEqual({ b: 'cdn.example.test' })

    serve([file('b', 'queued', '0', null)], { ...rates, waiting_for_host: [] })
    await store.refresh()
    expect(store.downloadHostWaits).toEqual({})
  })

  /** RD-1710-02: the reason a file became slow, gone with the next read that names none. */
  it('takes the reason a file is slow and drops it once it is over', async () => {
    const rates = { bytes_per_second: 9, transferring_remaining_bytes: null, eta_seconds: null }
    const entry = { id: 'a', bytes_per_second: 9, eta_seconds: null, connections: null }
    serve([file('a', 'downloading', '0', null)], { ...rates, downloads: [{ ...entry, slow_reason: 'hoster' }] })
    const store = useTransfersStore()
    await store.refresh()
    expect(store.downloadSlowReasons).toEqual({ a: 'hoster' })

    serve([file('a', 'downloading', '0', null)], { ...rates, downloads: [{ ...entry, slow_reason: null }] })
    await store.refresh()
    expect(store.downloadSlowReasons).toEqual({})
  })

  /** RD-1640-08: a file only the reconnect has paused goes on by itself; there is nothing to resume. */
  it('offers no resume while only the reconnect has files paused', async () => {
    const rates = { bytes_per_second: 0, transferring_remaining_bytes: null, eta_seconds: null, downloads: [] }
    const held = file('a', 'paused', '0', null)
    serve([held], { ...rates, paused_for_reconnect: ['a'] })
    const store = useTransfersStore()
    await store.refresh()
    expect(store.globalControl).toBe('pause')
    vi.mocked(api.POST).mockResolvedValueOnce({ data: { affected: 1, errors: [] } } as never)
    await store.controlAll('pause')
    expect(api.POST).toHaveBeenCalledTimes(1)

    serve([held], { ...rates, paused_for_reconnect: [] })
    await store.refresh()
    expect(store.globalControl).toBe('resume')
  })

  /** RD-1540-01: the queued files every account of their hoster is held for, and until when. */
  it('takes the files waiting for an account of their hoster and drops them once none waits', async () => {
    const rates = { bytes_per_second: 0, transferring_remaining_bytes: null, eta_seconds: null, downloads: [] }
    const until = '2026-12-08T12:00:00Z'
    serve([file('b', 'queued', '0', null)], { ...rates, waiting_for_accounts: [{ id: 'b', host: 'rapidgator.net', until }] })
    const store = useTransfersStore()
    await store.refresh()
    expect(store.downloadAccountWaits).toEqual({ b: { host: 'rapidgator.net', until } })

    serve([file('b', 'queued', '0', null)], { ...rates, waiting_for_accounts: [] })
    await store.refresh()
    expect(store.downloadAccountWaits).toEqual({})
  })
})
