/**
 * The poll interval is obligatory (RD-1110-10, RD-1120-09).
 *
 * The API types it as a plain number, so an emptied field is not sent as `null`: the field is
 * `required`, and the browser holds the form's submit until it holds a number again.
 */
import { fireEvent, screen, waitFor } from '@testing-library/vue'
import { describe, expect, it, vi } from 'vitest'
import { apiClientMock, toastMock } from '@/test/mocks'
import { defineComponent, ref } from 'vue'

import common from '@/locales/en/common.json'
import subscriptions from '@/locales/en/subscriptions.json'
import { describedField, mountComponent } from '@/test/mount'

const post = vi.hoisted(() => vi.fn())
const put = vi.hoisted(() => vi.fn())
vi.mock('@/api/client', () => apiClientMock({ GET: vi.fn(async () => ({ data: [] })), POST: post, PUT: put, responseError: () => '' }))
vi.mock('@nuxt/ui/composables', () => toastMock({ answer: null }))

import SubscriptionForm from './SubscriptionForm.vue'

/** The form with a button that starts the edit of `subscription`, as the list does. */
function mountEditing(subscription: unknown) {
  const Harness = defineComponent({
    components: { SubscriptionForm },
    setup() {
      const form = ref<{ edit: (subscription: unknown) => void } | null>(null)
      const editing = ref<string | null>(null)
      return { form, editing, start: () => form.value?.edit(subscription) }
    },
    template: '<SubscriptionForm ref="form" v-model:editing="editing" :categories="[]" /><button @click="start">start</button>'
  })
  return mountComponent(Harness, { messages: { subscriptions }, stubs: { UFormField: describedField } })
}

describe('the poll interval of a subscription', () => {
  it('holds the submit while it is empty', async () => {
    mountComponent(SubscriptionForm, { messages: { subscriptions }, props: { categories: [], editing: null } })
    const interval = screen.getByLabelText(subscriptions.form.interval) as HTMLInputElement
    expect(interval.validity.valueMissing).toBe(false)

    await fireEvent.update(interval, '')

    expect(interval.validity.valueMissing).toBe(true)
  })
})

/** RD-1650-08: the stored key belongs to the kind and the server it was entered for. */
describe('a moved subscription', () => {
  const STORED = {
    id: 's1', name: 'Indexer', url: 'https://api-a.example/api', kind: 'indexer', enabled: true, mode: 'review',
    category_id: null, priority: null, interval_seconds: 3600, filters: {}, backlog: { mode: 'from_now' },
    category_map: [], source_categories: [], every_release: false, view: 'list', autoplay: false, card_ratio: '2:1',
    schedule: null, script_arguments: [], indexer_search: {}, git_release: {}, has_secret: true
  }

  it('asks for the key again at another server, or goes on without it', async () => {
    put.mockReset()
    put.mockResolvedValue({ data: STORED })
    mountEditing(STORED)
    await fireEvent.click(screen.getByText('start'))
    const key = await screen.findByTestId('subscription-api-key') as HTMLInputElement
    const url = screen.getByTestId('subscription-url')

    await fireEvent.update(url, 'https://API-a.example:443/api?cat=5000')
    expect(key.required).toBe(false)
    await fireEvent.update(url, 'https://api-b.example/api')
    expect(key.required).toBe(true)
    expect(screen.getByText(common.forms.credential_address_changed)).toBeTruthy()

    await fireEvent.click(screen.getByRole('switch', { name: common.forms.credential_leave_out }))
    expect(key.required).toBe(false)
    await fireEvent.submit(url.closest('form') as HTMLFormElement)
    await waitFor(() => expect(put).toHaveBeenCalled())
    expect(put.mock.calls[0]?.[1]?.body).toMatchObject({ url: 'https://api-b.example/api', clear_api_key: true })
  })
})

/** RD-1650-30: what is set through the API stays, and the form says so. */
describe('a subscription with filters the form has no field for', () => {
  const STORED = {
    id: 's2', name: 'Feed', url: 'https://example.com/feed', kind: 'feed', enabled: false, mode: 'review',
    category_id: null, priority: null, interval_seconds: 3600,
    filters: {
      title_contains: [], title_excludes: [], languages: ['de', 'en'], min_duration_seconds: 600,
      max_duration_seconds: 5400, published_after: null, min_height: 1080
    },
    backlog: { mode: 'since', since: '2026-02-03T00:00:00Z' }, category_map: [], source_categories: [],
    every_release: false, view: 'list', autoplay: false, card_ratio: '2:1', schedule: null, script_arguments: [],
    indexer_search: {}, git_release: {}, allow_local_network: false, has_secret: false
  }

  it('names them with their values and sends them back, still switched off', async () => {
    put.mockReset()
    put.mockResolvedValue({ data: STORED })
    mountEditing(STORED)
    expect(screen.queryByTestId('subscription-api-filters')).toBeNull()
    await fireEvent.click(screen.getByText('start'))

    const line = (await screen.findByTestId('subscription-api-filters')).textContent ?? ''
    for (const part of ['de, en', '10:00', '1:30:00', '1080']) expect(line).toContain(part)
    expect(line).not.toContain('Published after')

    await fireEvent.submit(screen.getByTestId('subscription-url').closest('form') as HTMLFormElement)
    await waitFor(() => expect(put).toHaveBeenCalled())
    const { id: _id, has_secret: _secret, ...request } = STORED
    expect(put.mock.calls[0]?.[1]?.body).toEqual({ ...request, indexer_id: null, api_key: null })
  })

  it('says nothing about a subscription without them', async () => {
    mountEditing({ ...STORED, filters: { title_contains: ['live'] } })
    await fireEvent.click(screen.getByText('start'))
    await waitFor(() => expect((screen.getByTestId('subscription-url') as HTMLInputElement).value).toBe(STORED.url))
    expect(screen.queryByTestId('subscription-api-filters')).toBeNull()
  })
})

/** RD-1660-04: a new subscription says who decides, a stored one shows what was decided. */
describe('whether the entries may point into the own network', () => {
  const field = subscriptions.form.reach

  it('is left to the service for a new subscription, with the rule beside it', async () => {
    post.mockReset()
    post.mockResolvedValue({ data: {} })
    mountComponent(SubscriptionForm, {
      messages: { subscriptions },
      props: { categories: [], editing: null },
      stubs: { UFormField: describedField }
    })
    expect(screen.getByText(subscriptions.form.reach_auto_description, { exact: false })).toBeTruthy()

    await fireEvent.update(screen.getByTestId('subscription-name'), 'Feed')
    const url = screen.getByTestId('subscription-url')
    await fireEvent.update(url, 'https://example.com/feed')
    await fireEvent.submit(url.closest('form') as HTMLFormElement)
    await waitFor(() => expect(post).toHaveBeenCalled())
    expect(post.mock.calls[0]?.[1]?.body).toMatchObject({ allow_local_network: null })
  })

  it('is a switch for a stored one, and the change is sent', async () => {
    const STORED = {
      id: 's3', name: 'Feed', url: 'https://example.com/feed', kind: 'feed', enabled: true, mode: 'review',
      interval_seconds: 3600, allow_local_network: false
    }
    put.mockReset()
    put.mockResolvedValue({ data: STORED })
    mountEditing(STORED)
    await fireEvent.click(screen.getByText('start'))
    const toggle = await screen.findByRole('switch', { name: field })
    expect(toggle.getAttribute('aria-checked')).toBe('false')
    expect(screen.queryByText(subscriptions.form.reach_auto_description, { exact: false })).toBeNull()

    await fireEvent.click(toggle)
    await fireEvent.submit(screen.getByTestId('subscription-url').closest('form') as HTMLFormElement)
    await waitFor(() => expect(put).toHaveBeenCalled())
    expect(put.mock.calls[0]?.[1]?.body).toMatchObject({ allow_local_network: true })
  })
})
