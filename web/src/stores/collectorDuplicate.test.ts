import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { apiClientMock, eventStreamMock } from '@/test/mocks'

import { api } from '@/api/client'
import server from '@/locales/en/server.json'

import { useCollectorStore } from './collector'
import { duplicatePackageOf } from './collectorShared'

vi.mock('@/api/client', async importOriginal => apiClientMock({}, await importOriginal<Record<string, unknown>>()))
vi.mock('@/composables/useEventStream', () => eventStreamMock())
vi.mock('@/composables/useNotifications', () => ({ useNotifications: () => ({ notify: vi.fn() }) }))

/** What the service answers for an NZB that is already a queue package (RD-1590-14). */
const ALREADY_QUEUED = {
  error: { error: 'NZB import is already in the download list', code: 'nzb.already_enqueued', params: { package_id: 'pkg-7' } },
  response: { status: 409 }
}

describe('collector store: an NZB already in the download list', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
    vi.mocked(api.POST).mockReset()
    vi.mocked(api.GET).mockReset()
    vi.mocked(api.GET).mockResolvedValue({ data: [] } as never)
  })

  it('says so in words and keeps the package it is in, for the jump there', async () => {
    vi.mocked(api.POST).mockResolvedValueOnce(ALREADY_QUEUED as never)
    const store = useCollectorStore()

    const result = await store.enqueuePackages(['cpkg-1'])

    expect(result.created).toBe(0)
    expect(store.error).toBe(server.codes['nzb.already_enqueued'])
    expect(store.queuedDuplicate).toBe('pkg-7')
  })

  it('forgets the package with the next enqueue, whatever it answers', async () => {
    vi.mocked(api.POST)
      .mockResolvedValueOnce(ALREADY_QUEUED as never)
      .mockResolvedValueOnce({ error: { error: 'busy', code: 'collector.package_busy' }, response: { status: 409 } } as never)
    const store = useCollectorStore()

    await store.enqueuePackages(['cpkg-1'])
    await store.enqueuePackages(['cpkg-2'])

    expect(store.queuedDuplicate).toBeNull()
  })

  it('names a package only for that refusal, and only when the service sent one', () => {
    expect(duplicatePackageOf(ALREADY_QUEUED)).toBe('pkg-7')
    expect(duplicatePackageOf({ error: { code: 'nzb.already_enqueued' } })).toBeNull()
    expect(duplicatePackageOf({ error: { code: 'collector.package_busy', params: { package_id: 'pkg-7' } } })).toBeNull()
    expect(duplicatePackageOf(null)).toBeNull()
  })
})
