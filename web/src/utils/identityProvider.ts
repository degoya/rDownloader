/**
 * Signing in through an identity provider (RD-190-15): the browser navigations the flow is made of.
 *
 * The service names the provider's address and answers the callback with a redirect back, so this
 * module only leaves the page and reads what came back. A refused sign-in comes back as `?oidc_error=<code>` (and `?oidc_name=` for an account
 * that is not the administrator); a link as `?oidc=linked`.
 */
import { BASE_PATH } from '@/basePath'

/** Leaves the application for `url`. A function of its own so tests can stand in for it. */
export function leaveFor(url: string): void {
  window.location.assign(url)
}

/** The page on screen as a path inside the application, for a sign-in that comes back to it. */
export function currentPage(): string {
  const path = window.location.pathname.slice(BASE_PATH.length) || '/'
  return `${path}${window.location.search}`
}

/** What the provider's redirect back left in the address, if anything. */
interface ProviderReturn {
  /** The stable code of a refused sign-in or link. */
  error: string | null
  /** The name the provider reported for an account that is not the administrator. */
  name: string | null
  /** A link finished. */
  linked: boolean
}

export function readProviderReturn(search: string): ProviderReturn {
  const params = new URLSearchParams(search)
  return {
    error: params.get('oidc_error'),
    name: params.get('oidc_name'),
    linked: params.get('oidc') === 'linked'
  }
}

/**
 * The address without what the provider's redirect back added, so a reload does not show the
 * same refusal again.
 */
export function withoutProviderReturn(href: string): string {
  const url = new URL(href)
  for (const name of ['oidc_error', 'oidc_name', 'oidc']) url.searchParams.delete(name)
  return `${url.pathname}${url.search}${url.hash}`
}
