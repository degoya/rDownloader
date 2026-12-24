/**
 * An edit gives back what the livestream forms do not show (RD-1650-30): a channel's subtitle and
 * chat sidecars, its whole recording policy behind the row's switch, a schedule's switch and a
 * one-off schedule's moment. Each compares the whole request.
 */
import { fireEvent, screen, waitFor, within } from '@testing-library/vue'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { apiClientMock, confirmMock, eventStreamMock, toastMock } from '@/test/mocks'

import common from '@/locales/en/common.json'
import en from '@/locales/en/streams.json'
import { mountComponent } from '@/test/mount'

import StreamsView from './StreamsView.vue'

const get = vi.fn()
const put = vi.fn()
vi.mock('@/api/client', () => apiClientMock({
  GET: (...args: unknown[]) => get(...args),
  PUT: (...args: unknown[]) => put(...args),
  responseError: vi.fn()
}))
vi.mock('@/composables/useEventStream', () => eventStreamMock())
vi.mock('@/composables/useConfirm', () => confirmMock(vi.fn()))
vi.mock('@nuxt/ui/composables', () => toastMock())

const CHANNEL = {
  url: 'https://example.com/live', name: 'Example channel', quality: '720p', category_id: 'cat-1', enabled: false,
  recording: {
    split: { mode: 'size', value: 700 }, remux: 'mkv',
    sidecars: { metadata: true, thumbnail: false, subtitles: true, chat: true }, reconnect_delay_seconds: 20
  }
}
const COMMON = {
  channel_id: 'c1', name: 'Evening show', enabled: false, timezone: 'Europe/Berlin', window_minutes: 90,
  lead_minutes: 4, trail_minutes: 15, replay_from_start: true
}
const WEEKLY = { ...COMMON, kind: 'weekly', days: [1, 3], start_minute: 1215 }
const ONCE = { ...COMMON, kind: 'once', start: '2027-03-04T18:30:00Z' }

function mount(schedule: object = WEEKLY) {
  get.mockImplementation(async (path: string) => {
    if (path === '/api/v1/streams/channels') return { data: [{ id: 'c1', ...CHANNEL }] }
    if (path === '/api/v1/streams/schedules') return { data: [{ id: 's1', ...schedule }] }
    return { data: [] }
  })
  mountComponent(StreamsView, { messages: { streams: en } })
}

async function sent(): Promise<unknown> {
  await waitFor(() => expect(put).toHaveBeenCalledTimes(1))
  return put.mock.calls[0]?.[1]?.body
}

async function editSchedule(): Promise<HTMLFormElement> {
  const row = await screen.findByTestId('schedule-row')
  await fireEvent.click(within(row).getByRole('button', { name: common.actions.edit }))
  await waitFor(() => expect((screen.getByTestId('schedule-name') as HTMLInputElement).value).toBe(COMMON.name))
  return screen.getByTestId('schedule-name').closest('form') as HTMLFormElement
}

describe('StreamsView, what the forms do not show', () => {
  beforeEach(() => {
    get.mockReset()
    put.mockReset()
    put.mockResolvedValue({ data: { id: 'c1', ...CHANNEL } })
  })

  it('saves a channel with the sidecars set through the API', async () => {
    mount()
    await screen.findByTestId('schedule-row')
    // The first Edit on the page is the channel's.
    await fireEvent.click(screen.getAllByRole('button', { name: common.actions.edit })[0] as HTMLElement)
    await fireEvent.submit(screen.getByTestId('channel-form'))
    expect(await sent()).toEqual(CHANNEL)
  })

  it('switches a channel on without touching how it records', async () => {
    mount()
    await screen.findByTestId('schedule-row')
    // The form's own switch comes first, the row's last.
    await fireEvent.click(screen.getAllByRole('switch', { name: en.form.enabled_label }).at(-1) as HTMLElement)
    expect(await sent()).toEqual({ ...CHANNEL, enabled: true })
  })

  it('saves a weekly schedule as it was, still switched off', async () => {
    mount()
    await fireEvent.submit(await editSchedule())
    expect(await sent()).toEqual(WEEKLY)
  })

  it('keeps a one-off schedule one-off and says when it records', async () => {
    mount(ONCE)
    const form = await editSchedule()
    expect(screen.getByTestId('schedule-once').textContent).toContain('2027')
    expect(within(form).queryByText(en.schedules.start)).toBeNull()
    await fireEvent.submit(form)
    expect(await sent()).toEqual(ONCE)
  })

  it('makes a one-off schedule weekly once a weekday is ticked', async () => {
    mount(ONCE)
    const form = await editSchedule()
    await fireEvent.click(within(form).getByRole('checkbox', { name: common.weekdays.tue }))
    expect(within(form).getByText(en.schedules.start)).toBeTruthy()
    await fireEvent.submit(form)
    expect(await sent()).toEqual({ ...COMMON, kind: 'weekly', days: [2], start_minute: 0 })
  })
})
