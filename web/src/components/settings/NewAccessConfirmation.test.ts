/** What is asked before a session hands out new access (RD-1750-06). */
import { fireEvent, screen } from '@testing-library/vue'
import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { apiClientMock } from '@/test/mocks'

import system from '@/locales/en/system.json'
import { useSessionStore } from '@/stores/session'
import { mountComponent, settle } from '@/test/mount'

vi.mock('@/api/client', () => apiClientMock())

const { default: NewAccessConfirmation } = await import('./NewAccessConfirmation.vue')
const en = system.new_access

function mount() {
  return mountComponent(NewAccessConfirmation, { props: { modelValue: '' }, messages: { system }, keepPinia: true })
}

describe('NewAccessConfirmation', () => {
  beforeEach(() => setActivePinia(createPinia()))

  it('asks somebody who signed in with the password for it, and offers nothing else', () => {
    useSessionStore().signedInWith = 'password'
    mount()
    expect(document.querySelector('input[type="password"]')?.hasAttribute('required')).toBe(true)
    expect(screen.queryByText(en.passkey)).toBeNull()
  })

  it('lets a passkey stand in, and keeps the choice to stay signed in', async () => {
    const session = useSessionStore()
    session.signedInWith = 'passkey'
    session.passkeyOffered = true
    session.staysSignedIn = true
    const again = vi.spyOn(session, 'submitPasskey').mockResolvedValue(true)
    mount()
    expect(document.querySelector('input[type="password"]')?.hasAttribute('required')).toBe(false)
    await fireEvent.click(screen.getByText(en.passkey))
    await settle()
    expect(again).toHaveBeenCalledWith(true)
    expect(screen.getByRole('status').textContent).toBe(en.done)
  })

  it('goes to the identity provider and comes back to this page', async () => {
    window.history.replaceState(null, '', '/settings/clients?tab=api')
    const session = useSessionStore()
    session.signedInWith = 'provider'
    session.providerName = 'Pocket ID'
    const start = vi.spyOn(session, 'signInWithProvider').mockResolvedValue()
    mount()
    await fireEvent.click(screen.getByText('Sign in again with Pocket ID'))
    expect(start).toHaveBeenCalledWith('/settings/clients?tab=api', false)
  })

  it('shows nothing while the sign-in is switched off for this computer', () => {
    useSessionStore().loginDisabled = true
    mount()
    expect(screen.queryByTestId('new-access-confirmation')).toBeNull()
  })
})
