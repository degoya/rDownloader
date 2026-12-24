/**
 * RD-1650-24: the places that list a stored poll error — a subscription, one of its runs, a stream
 * channel, a recording — read it through one component: a code in words, anything else as a
 * sentence with the raw text visible under it.
 */
import { fireEvent, screen, waitFor } from '@testing-library/vue'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { apiClientMock, confirmMock, eventStreamMock, toastMock } from '@/test/mocks'

import common from '@/locales/en/common.json'
import server from '@/locales/en/server.json'
import streams from '@/locales/en/streams.json'
import subscriptions from '@/locales/en/subscriptions.json'
import { useStreamsStore } from '@/stores/streams'
import { mountComponent, settle } from '@/test/mount'

const get = vi.fn()
vi.mock('@/api/client', () => apiClientMock({ GET: (...args: unknown[]) => get(...args), responseError: vi.fn() }))
vi.mock('@/composables/useEventStream', () => eventStreamMock())
vi.mock('@/composables/useConfirm', () => confirmMock())
vi.mock('@nuxt/ui/composables', () => toastMock())

const { default: StreamsView } = await import('./StreamsView.vue')
const { default: SubscriptionsView } = await import('./SubscriptionsView.vue')

const CODE = 'script.batch_arguments_refused'
const KNOWN = server.codes[CODE]
const RAW = 'connection reset by peer'

/** What both kinds of stored error look like, once each. */
async function expectBoth(): Promise<void> {
  await waitFor(() => expect(screen.getByText(KNOWN)).toBeTruthy())
  expect(screen.queryByText(CODE)).toBeNull()
  expect(screen.getByText(common.errors.poll_failed)).toBeTruthy()
  expect(screen.getByTestId('poll-error-detail').textContent).toBe(`Message: “${RAW}”`)
}

function subscription(id: string, last_error: string | null) {
  return { id, name: id, url: `https://feeds.example/${id}`, kind: 'feed', enabled: true, mode: 'review', interval_seconds: 3600, last_error }
}

describe('a stored poll error', () => {
  beforeEach(() => {
    get.mockReset()
    get.mockResolvedValue({ data: [] })
  })

  it('reads in the subscription list', async () => {
    get.mockImplementation(async (path: string) => ({
      data: path === '/api/v1/subscriptions' ? [subscription('s1', CODE), subscription('s2', RAW)] : []
    }))
    mountComponent(SubscriptionsView, { messages: { subscriptions } })
    await expectBoth()
  })

  it('reads in the runs of a subscription', async () => {
    const run = (id: string, error: string) => ({ id, started_at: '2026-10-07T10:00:00Z', found: 0, accepted: 0, skipped: 0, error })
    get.mockImplementation(async (path: string) => {
      if (path === '/api/v1/subscriptions') return { data: [subscription('s1', null)] }
      if (path === '/api/v1/subscriptions/{id}/runs') return { data: [run('r1', CODE), run('r2', RAW)] }
      if (path === '/api/v1/subscriptions/{id}/items/page') {
        return { data: { items: [], total: 0, counts: { pending: 0, queued: 0, dismissed: 0, skipped: 0 }, run_total: 2 } }
      }
      return { data: [] }
    })
    mountComponent(SubscriptionsView, { messages: { subscriptions } })
    await fireEvent.click(await screen.findByRole('button', { name: subscriptions.actions.details }))
    await expectBoth()
  })

  it('reads beside a stream channel, not only in its tooltip', async () => {
    mountComponent(StreamsView, { messages: { streams } })
    await settle()
    useStreamsStore().channels = [
      { id: 'c1', name: 'One', url: 'https://example.com/1', enabled: true, last_error: CODE },
      { id: 'c2', name: 'Two', url: 'https://example.com/2', enabled: true, last_error: RAW }
    ] as never
    await expectBoth()
  })

  it('reads beside a recording of a schedule', async () => {
    const run = (id: string, error: string) => ({ id, schedule_id: 'e1', state: 'failed', starts_at: '2026-10-07T10:00:00Z', replay_used: false, error })
    get.mockImplementation(async (path: string) => {
      if (path === '/api/v1/streams/channels') return { data: [{ id: 'c1', name: 'One', url: 'https://example.com/1', enabled: true }] }
      return { data: [] }
    })
    mountComponent(StreamsView, { messages: { streams } })
    await settle()
    const store = useStreamsStore()
    store.channels = [{ id: 'c1', name: 'One', url: 'https://example.com/1', enabled: true }] as never
    store.schedules = [{ id: 'e1', name: 'Evening', channel_id: 'c1', timezone: 'UTC' }] as never
    store.runs = [run('r1', CODE), run('r2', RAW)] as never
    await expectBoth()
  })
})
