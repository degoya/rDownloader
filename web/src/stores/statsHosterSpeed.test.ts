/** The speed per hoster beside the statistics (RD-1750-02): it follows the chosen range. */
import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { apiClientMock, eventStreamMock } from '@/test/mocks'

import { readHosterSpeed, type HosterSpeed } from '@/api/hosterSpeed'

import { useStatsStore } from './stats'

vi.mock('@/api/client', () => apiClientMock({ GET: vi.fn(async () => ({ data: undefined })) }))
vi.mock('@/api/hosterSpeed', () => ({ readHosterSpeed: vi.fn() }))
vi.mock('@/composables/useEventStream', () => eventStreamMock())

function answer(range: string): HosterSpeed {
  return { range, hosters: [] } as unknown as HosterSpeed
}

describe('the speed per hoster in the stats store', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
    vi.mocked(readHosterSpeed).mockReset()
  })

  it('asks for the range the page shows, and keeps the last figures when a read fails', async () => {
    vi.mocked(readHosterSpeed).mockImplementation(async range => answer(range))
    const store = useStatsStore()
    await store.refresh()
    await store.setRange('month')
    await vi.waitFor(() => expect(store.hosterSpeed?.range).toBe('month'))
    vi.mocked(readHosterSpeed).mockResolvedValue(null)
    await store.refresh()
    expect(readHosterSpeed).toHaveBeenLastCalledWith('month')
    expect(store.hosterSpeed?.range).toBe('month')
  })

  it('drops a late answer for a range the reader has left', async () => {
    let late: (value: HosterSpeed) => void = () => {}
    vi.mocked(readHosterSpeed).mockImplementation(range => range === 'day'
      ? new Promise((resolve) => { late = resolve })
      : Promise.resolve(answer(range)))
    const store = useStatsStore()
    await store.refresh()
    await store.setRange('week')
    await vi.waitFor(() => expect(store.hosterSpeed?.range).toBe('week'))
    late(answer('day'))
    await Promise.resolve()
    await Promise.resolve()
    expect(store.hosterSpeed?.range).toBe('week')
  })
})
