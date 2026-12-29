import { describe, expect, it } from 'vitest'

import { currentPage, readProviderReturn, withoutProviderReturn } from './identityProvider'

describe('identity provider navigations', () => {
  it('names the page the sign-in screen covers', () => {
    window.history.replaceState(null, '', '/downloads?view=packages')
    expect(currentPage()).toBe('/downloads?view=packages')
  })

  it('reads a refusal, the reported name and a finished link from the address', () => {
    expect(readProviderReturn('?oidc_error=auth.oidc_not_administrator&oidc_name=Jane+Doe')).toEqual({
      error: 'auth.oidc_not_administrator',
      name: 'Jane Doe',
      linked: false
    })
    expect(readProviderReturn('?oidc=linked').linked).toBe(true)
    expect(readProviderReturn('').error).toBeNull()
  })

  it('removes only what the redirect back added', () => {
    expect(
      withoutProviderReturn('https://dl.example.com/settings/security?tab=signin&oidc=linked#x')
    ).toBe('/settings/security?tab=signin#x')
    expect(withoutProviderReturn('https://dl.example.com/?oidc_error=a&oidc_name=b')).toBe('/')
  })
})
