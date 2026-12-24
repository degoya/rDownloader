/**
 * RD-1650-08: an account's credentials belong to its provider. Another provider in the form asks
 * for each stored one again, and a credential the new provider has no field for goes with the old.
 */
import { fireEvent, screen, waitFor } from '@testing-library/vue'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { apiClientMock, confirmMock, eventStreamMock, toastMock } from '@/test/mocks'

import common from '@/locales/en/common.json'
import network from '@/locales/en/network.json'
import { describedField, mountComponent } from '@/test/mount'

const get = vi.fn()
const put = vi.fn()
vi.mock('@/api/client', () => apiClientMock({ GET: (...args: unknown[]) => get(...args), PUT: (...args: unknown[]) => put(...args) }))
vi.mock('@/composables/useConfirm', () => confirmMock())
vi.mock('@nuxt/ui/composables', () => toastMock())
vi.mock('@/composables/useEventStream', () => eventStreamMock({ subscribeEvents: () => () => {} }))

const { default: SettingsAccountsCard } = await import('./SettingsAccountsCard.vue')

const provider = (slug: string, credentials: string) => ({
  slug, display_name: slug, kind: 'hoster', credentials, credential_modes: [], username_required: false, device_flow: false
})
const ACCOUNT = {
  id: 'a1', label: 'Mine', provider: 'first', username: null, enabled: true,
  has_secret: true, has_cookies: true, credential_mode: null, proxy_profile_id: null
}

describe('an account moved to another provider', () => {
  beforeEach(() => {
    put.mockReset()
    put.mockResolvedValue({ data: ACCOUNT })
    get.mockImplementation(async (path: string) => {
      if (path === '/api/v1/providers') return { data: [provider('first', 'api_key'), provider('second', 'api_key'), provider('third', 'cookies')] }
      return { data: path === '/api/v1/accounts' ? [ACCOUNT] : [] }
    })
  })

  async function edit(): Promise<HTMLSelectElement> {
    mountComponent(SettingsAccountsCard, { messages: { network }, stubs: { SettingsRemoteJobsCard: true, UFormField: describedField } })
    await screen.findByText('Mine')
    await fireEvent.click(screen.getByRole('button', { name: network.account.edit }))
    return await screen.findByLabelText(network.account.provider_label) as HTMLSelectElement
  }

  it('asks for the key and the cookies again, or for the word that they go', async () => {
    const picker = await edit()
    expect(screen.queryByText(common.forms.credential_address_changed)).toBeNull()

    await fireEvent.update(picker, 'second')
    expect(screen.getAllByText(common.forms.credential_address_changed)).toHaveLength(2)
    await fireEvent.click(screen.getByRole('switch', { name: network.account.clear_cookies }))
    expect(screen.getAllByText(common.forms.credential_address_changed)).toHaveLength(1)

    await fireEvent.update(picker, 'first')
    expect(screen.queryByText(common.forms.credential_address_changed)).toBeNull()
  })

  it('leaves a key behind that the new provider does not take', async () => {
    const picker = await edit()
    await fireEvent.update(picker, 'third')
    expect(screen.getAllByText(common.forms.credential_address_changed)).toHaveLength(1)
    await fireEvent.update(screen.getByLabelText(network.account.cookies_label), 'session=1')
    await fireEvent.submit(picker.closest('form') as HTMLFormElement)

    await waitFor(() => expect(put).toHaveBeenCalled())
    expect(put.mock.calls[0]?.[1]?.body).toMatchObject({ provider: 'third', clear_secret: true, cookies: 'session=1' })
  })
})
