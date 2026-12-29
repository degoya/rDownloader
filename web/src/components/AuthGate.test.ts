import { cleanup, fireEvent, screen } from '@testing-library/vue'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { apiClientMock } from '@/test/mocks'

import auth from '@/locales/en/auth.json'
import { useSessionStore } from '@/stores/session'
import { mountComponent } from '@/test/mount'

import AuthGate from './AuthGate.vue'

vi.mock('@/api/client', () => apiClientMock({
  // The signature under the form asks for the service's version.
  GET: vi.fn(async () => ({ data: {} })),
  responseError: vi.fn(() => 'refused')
}))
vi.mock('@/i18n/server', () => ({
  translateServerMessage: (message: { code?: string }) => `translated ${message.code}`
}))
vi.mock('@/utils/identityProvider', async (original) => ({
  ...(await original<typeof import('@/utils/identityProvider')>()),
  leaveFor: vi.fn()
}))

/** The notice, found by the role the view gives it: a refusal is announced (RD-1480-17). */
const UAlert = { props: ['title', 'description'], template: '<div>{{ title }} {{ description }}</div>' }

/** Over the Pinia the test made active: each test sets the session store up before the mount. */
function mount() {
  return mountComponent(AuthGate, { messages: { auth }, stubs: { UAlert }, keepPinia: true })
}

describe('AuthGate and the identity provider (RD-190-15)', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
    window.history.replaceState(null, '', '/downloads')
  })
  afterEach(() => cleanup())

  it('offers the provider by its name and starts there, coming back to this page', async () => {
    const session = useSessionStore()
    session.providerName = 'Pocket ID'
    const start = vi.spyOn(session, 'signInWithProvider')
    mount()

    await fireEvent.click(screen.getByText('Sign in with Pocket ID'))

    expect(start).toHaveBeenCalledWith('/downloads', false)
    // The password form stays below it while the password sign-in is on.
    expect(screen.getByText(auth.password)).toBeTruthy()
  })

  it('leaves out the password form once the password sign-in is switched off', () => {
    const session = useSessionStore()
    session.providerName = 'Pocket ID'
    session.passwordLogin = false
    mount()

    expect(screen.queryByText(auth.password)).toBeNull()
    expect(screen.getByText(auth.password_off)).toBeTruthy()
  })

  it('shows why the provider sign-in was refused, with the account it named, once', () => {
    window.history.replaceState(
      null,
      '',
      '/?oidc_error=auth.oidc_not_administrator&oidc_name=guest'
    )
    mount()

    expect(screen.getByRole('alert').textContent).toContain('translated auth.oidc_not_administrator')
    expect(screen.getByRole('alert').textContent).toContain('guest')
    expect(window.location.search).toBe('')
  })
})

describe('AuthGate\'s password field', () => {
  beforeEach(() => setActivePinia(createPinia()))
  afterEach(() => cleanup())

  it.each([[true, 'new-password'], [false, 'current-password']])('while setup is required (%s) asks the password manager for %s', (setup, expected) => {
    useSessionStore().setupRequired = setup
    const { container } = mount()
    expect(container.querySelector('input[type="password"]')?.getAttribute('autocomplete')).toBe(expected)
  })
})

describe('AuthGate and staying signed in (RD-1750-05)', () => {
  beforeEach(() => setActivePinia(createPinia()))
  afterEach(() => cleanup())

  it('offers the choice once, unticked, and only when the service does', () => {
    mount()
    expect(screen.queryByTestId('stay-signed-in')).toBeNull()
    cleanup()
    const session = useSessionStore()
    session.stayOffered = true
    mount()
    expect(screen.getByRole('checkbox').getAttribute('aria-checked') ?? 'false').toBe('false')
    cleanup()
    session.providerName = 'Pocket ID'
    session.passkeyOffered = true
    mount()
    expect(screen.getAllByRole('checkbox')).toHaveLength(1)
  })

  it('sends the choice with every way in', async () => {
    const session = useSessionStore()
    session.stayOffered = true
    session.providerName = 'Pocket ID'
    session.passkeyOffered = true
    const provider = vi.spyOn(session, 'signInWithProvider').mockResolvedValue()
    const passkey = vi.spyOn(session, 'submitPasskey').mockResolvedValue(true)
    mount()
    await fireEvent.click(screen.getByRole('checkbox'))
    await fireEvent.click(screen.getByText('Sign in with Pocket ID'))
    await fireEvent.click(screen.getByText(auth.passkey))
    expect(provider.mock.calls[0]?.[1]).toBe(true)
    expect(passkey).toHaveBeenCalledWith(true)
  })
})
