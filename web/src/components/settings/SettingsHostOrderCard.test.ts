/**
 * RD-1540-03: the card *Order per hoster*. Empty until a row is added; a row lists the hoster's
 * accounts in order, and *up* saves the new order at once.
 */
import { fireEvent, screen, waitFor, within } from '@testing-library/vue'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { apiClientMock, eventStreamMock } from '@/test/mocks'

import network from '@/locales/en/network.json'
import settingsMessages from '@/locales/en/settings.json'
import { mountComponent } from '@/test/mount'

const get = vi.fn()
const patch = vi.fn()
vi.mock('@/api/client', () => apiClientMock({
  GET: (...args: unknown[]) => get(...args),
  PATCH: (...args: unknown[]) => patch(...args)
}))
vi.mock('@/composables/useEventStream', () => eventStreamMock())

const { default: SettingsHostOrderCard } = await import('./SettingsHostOrderCard.vue')

const account = (id: string, label: string) => ({
  id, label, provider: id, username: null, enabled: true, has_secret: true, has_cookies: false,
  credential_mode: null, proxy_profile_id: null
})
const ACCOUNTS = [account('real', 'Real-Debrid'), account('all', 'AllDebrid')]

function serve(order: Record<string, string[]>): void {
  get.mockImplementation(async (path: string, init?: { params?: { path?: { id?: string } } }) => {
    if (path === '/api/v1/accounts') return { data: ACCOUNTS }
    if (path === '/api/v1/settings') return { data: { multihoster_host_order: order } }
    if (path === '/api/v1/accounts/{id}/hosters') {
      const id = init?.params?.path?.id
      return { data: { hosters: id === 'real' ? ['rapidgator.net', 'nitroflare.com'] : ['rapidgator.net'] } }
    }
    return { data: [] }
  })
}

function mount() {
  return mountComponent(SettingsHostOrderCard, { messages: { network, settings: settingsMessages } })
}

describe('SettingsHostOrderCard', () => {
  beforeEach(() => {
    get.mockReset()
    patch.mockReset()
  })

  it('is empty until a row is added', async () => {
    serve({})
    mount()

    expect((await screen.findByTestId('host-order-empty')).textContent).toContain(settingsMessages.host_order.empty)
  })

  it('lists a row\'s accounts in its order and saves the order up gives it', async () => {
    serve({ 'rapidgator.net': ['all', 'real'] })
    patch.mockResolvedValue({ data: { multihoster_host_order: { 'rapidgator.net': ['real', 'all'] } } })
    mount()

    const row = await screen.findByTestId('host-order-row-rapidgator.net')
    await waitFor(() => expect(within(row).getAllByRole('listitem').map(item => item.textContent)).toEqual([
      expect.stringContaining('AllDebrid'),
      expect.stringContaining('Real-Debrid')
    ]))
    const up = within(row).getAllByRole('button', { name: network.account.move_up })
    expect((up[0] as HTMLButtonElement).disabled).toBe(true)

    await fireEvent.click(up[1]!)

    expect(patch).toHaveBeenCalledWith('/api/v1/settings', { body: { multihoster_host_order: { 'rapidgator.net': ['real', 'all'] } } })
    await waitFor(() => expect(within(screen.getByTestId('host-order-row-rapidgator.net')).getAllByRole('listitem')[0]!.textContent).toContain('Real-Debrid'))
  })
})
