/**
 * RD-1540-02: the accounts list's order is the order the multihosters that cover a hoster are
 * offered its links in. *Up* and *down* on a row send the whole new order; the first row cannot
 * go up and the last cannot go down.
 */
import { fireEvent, screen, waitFor, within } from '@testing-library/vue'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { apiClientMock, confirmMock, eventStreamMock, toastMock } from '@/test/mocks'

import network from '@/locales/en/network.json'
import { mountComponent } from '@/test/mount'

const get = vi.fn()
const put = vi.fn()
vi.mock('@/api/client', () => apiClientMock({
  GET: (...args: unknown[]) => get(...args),
  PUT: (...args: unknown[]) => put(...args)
}))
vi.mock('@/composables/useConfirm', () => confirmMock())
vi.mock('@nuxt/ui/composables', () => toastMock())
vi.mock('@/composables/useEventStream', () => eventStreamMock())

const { default: SettingsAccountsCard } = await import('./SettingsAccountsCard.vue')

const BASE = {
  username: null,
  enabled: true,
  has_secret: true,
  has_cookies: false,
  credential_mode: null,
  proxy_profile_id: null
}
const ACCOUNTS = [
  { ...BASE, id: 'all', label: 'AllDebrid', provider: 'alldebrid', sort_order: 0 },
  { ...BASE, id: 'real', label: 'Real-Debrid', provider: 'realdebrid', sort_order: 1 }
]

async function row(label: string): Promise<HTMLElement> {
  return (await screen.findByText(label)).closest('.border') as HTMLElement
}

function button(element: HTMLElement, name: string): HTMLButtonElement {
  const actions = element.querySelector('[data-account-actions]') as HTMLElement
  return within(actions).getByRole('button', { name }) as HTMLButtonElement
}

describe('SettingsAccountsCard account order', () => {
  beforeEach(() => {
    get.mockReset()
    put.mockReset()
    get.mockImplementation(async (path: string) => {
      if (path === '/api/v1/accounts') return { data: ACCOUNTS }
      if (path.includes('/auth') || path.includes('/browser-session')) return { data: null }
      return { data: [] }
    })
  })

  it('says what the order decides above the list', async () => {
    mountComponent(SettingsAccountsCard, { messages: { network } })

    expect((await screen.findByTestId('account-order-hint')).textContent).toBe(network.account.order_hint)
  })

  it('offers no way up from the top row and none down from the last', async () => {
    mountComponent(SettingsAccountsCard, { messages: { network } })

    const first = await row('AllDebrid')
    const last = await row('Real-Debrid')
    expect(button(first, network.account.move_up).disabled).toBe(true)
    expect(button(first, network.account.move_down).disabled).toBe(false)
    expect(button(last, network.account.move_up).disabled).toBe(false)
    expect(button(last, network.account.move_down).disabled).toBe(true)
  })

  it('sends the new order when a row moves up and shows the list the service answers', async () => {
    const reordered = [{ ...ACCOUNTS[1]!, sort_order: 0 }, { ...ACCOUNTS[0]!, sort_order: 1 }]
    put.mockResolvedValue({ data: reordered })
    mountComponent(SettingsAccountsCard, { messages: { network } })

    await fireEvent.click(button(await row('Real-Debrid'), network.account.move_up))

    expect(put).toHaveBeenCalledWith('/api/v1/accounts/order', { body: { account_ids: ['real', 'all'] } })
    await waitFor(() => {
      const labels = screen.getAllByText(/^(AllDebrid|Real-Debrid)$/).map(element => element.textContent)
      expect(labels).toEqual(['Real-Debrid', 'AllDebrid'])
    })
    expect(button(await row('Real-Debrid'), network.account.move_up).disabled).toBe(true)
  })
})
