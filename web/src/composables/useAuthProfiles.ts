import { storeToRefs } from 'pinia'
import { computed, ref } from 'vue'

import { api, responseError, resultMessage } from '@/api/client'
import type { ConfirmOptions } from '@/composables/useConfirm'
import { useEditableList } from '@/composables/useEditableList'
import { useAuthProfilesStore } from '@/stores/sharedResources'
import { sameHost } from '@/utils/credentialAddress'
import { trimmed } from '@/utils/values'
import type {
  AuthMethod,
  AuthProfile,
  AuthProfileSelection,
  CreateAuthProfile,
  UpdateAuthProfile
} from '@/api/types'

/** Editable shape of the profile form; credentials are write-only and never read back. */
export interface AuthProfileForm {
  name: string
  scope: string
  include_subdomains: boolean
  method: AuthMethod
  username: string
  secret: string
  certificate_pem: string
  expires_at: string
  enabled: boolean
}

export function emptyForm(): AuthProfileForm {
  return {
    name: '',
    scope: '',
    include_subdomains: true,
    method: 'cookies',
    username: '',
    secret: '',
    certificate_pem: '',
    expires_at: '',
    enabled: true
  }
}

/** Fills the form from a stored profile. Credential fields stay blank by design. */
export function formFor(profile: AuthProfile): AuthProfileForm {
  return {
    name: profile.name,
    scope: profile.path_prefix ? `${profile.host}${profile.path_prefix}` : profile.host,
    include_subdomains: profile.include_subdomains,
    method: profile.method,
    username: profile.username ?? '',
    secret: '',
    certificate_pem: '',
    expires_at: profile.expires_at?.slice(0, 10) ?? '',
    enabled: profile.enabled
  }
}

/** Local dates become an end-of-day UTC instant, matching what the user means by "until". */
function expiryAt(value: string): string | null {
  const text = value.trim()
  if (!text) return null
  const parsed = new Date(`${text}T23:59:59Z`)
  return Number.isNaN(parsed.getTime()) ? null : parsed.toISOString()
}

export function toCreateBody(form: AuthProfileForm): CreateAuthProfile {
  return {
    name: form.name.trim(),
    scope: form.scope.trim(),
    include_subdomains: form.include_subdomains,
    method: form.method,
    username: form.method === 'basic' ? trimmed(form.username) : null,
    secret: trimmed(form.secret),
    certificate_pem: trimmed(form.certificate_pem),
    expires_at: expiryAt(form.expires_at),
    enabled: form.enabled
  }
}

export function toUpdateBody(form: AuthProfileForm, clearCertificate: boolean): UpdateAuthProfile {
  return { ...toCreateBody(form), clear_certificate: clearCertificate }
}

/**
 * Whether the form makes a profile answer hosts its stored credentials were not entered for:
 * another host, or the subdomains of the same one (RD-1650-08). The path is not part of it.
 */
export function reachesFurther(form: AuthProfileForm, stored: AuthProfile): boolean {
  if (form.include_subdomains && !stored.include_subdomains) return true
  const scope = form.scope.trim()
  return !sameHost(stored.host, scope.replace(/^[a-z]+:\/\//i, '').replace(/[/?#].*$/, ''))
}

/** A profile whose expiry has passed is still listed, but no longer applied by the server. */
export function isExpired(profile: AuthProfile, now: Date = new Date()): boolean {
  return profile.expires_at != null && new Date(profile.expires_at).getTime() <= now.getTime()
}

/** Only an enabled, unexpired profile is actually used for a download. */
export function isUsable(profile: AuthProfile, now: Date = new Date()): boolean {
  return profile.enabled && !isExpired(profile, now)
}

/** Human-readable scope, matching how the server matches it. */
export function scopeLabel(profile: AuthProfile): string {
  const host = profile.include_subdomains ? `*.${profile.host}` : profile.host
  return `${host}${profile.path_prefix ?? ''}`
}

/**
 * Ranks profiles the way the server picks one: more host labels first, then the longer
 * path prefix. Used to show which profile would win for a given host.
 */
function specificity(profile: AuthProfile): [number, number] {
  return [profile.host.split('.').length, profile.path_prefix?.length ?? 0]
}

function hostMatches(profile: AuthProfile, host: string): boolean {
  const target = host.replace(/\.$/, '').toLowerCase()
  if (target === profile.host) return true
  return profile.include_subdomains && target.endsWith(`.${profile.host}`)
}

function pathMatches(profile: AuthProfile, path: string): boolean {
  const prefix = (profile.path_prefix ?? '').replace(/\/+$/, '')
  if (!prefix) return true
  if (!path.startsWith(prefix)) return false
  const rest = path.slice(prefix.length)
  return rest === '' || rest.startsWith('/')
}

/**
 * The profile the server would apply to `url`, or null. Mirrors `AuthScope::matches_url`
 * plus the specificity ranking so the UI can preview the choice without a round trip.
 */
export function matchFor(profiles: AuthProfile[], url: string, now: Date = new Date()): AuthProfile | null {
  let parsed: URL
  try {
    parsed = new URL(/^[a-z]+:\/\//i.test(url) ? url : `https://${url}`)
  } catch {
    return null
  }
  const host = parsed.hostname
  const candidates = profiles.filter(
    profile => isUsable(profile, now) && hostMatches(profile, host) && pathMatches(profile, parsed.pathname)
  )
  return candidates.reduce<AuthProfile | null>((best, profile) => {
    if (!best) return profile
    const [labels, path] = specificity(profile)
    const [bestLabels, bestPath] = specificity(best)
    if (labels !== bestLabels) return labels > bestLabels ? profile : best
    if (path !== bestPath) return path > bestPath ? profile : best
    return best
  }, null)
}

/** What one save sends: the form, and on an edit whether the stored certificate goes. */
interface AuthProfileSave {
  form: AuthProfileForm
  clearCertificate: boolean
}

/**
 * CRUD state for the auth profile settings card. Kept out of the component so the rules
 * above stay testable on their own.
 *
 * The list is the shared copy (RD-1560-19), edited in place through `useEditableList`
 * (RD-1560-36): a profile saved here is offered by every selector at once, and the form is left
 * the moment the profile it shows is deleted. The card keeps its form; it hands over how to clear
 * it and how to ask before a delete. A refused save stands at the form (`formError`); every other
 * failure and every success goes out through `emit`.
 */
export function useAuthProfiles(
  emit: (event: 'message' | 'error', text: string) => void,
  card: { resetForm: () => void, confirmDelete: (profile: AuthProfile) => ConfirmOptions }
) {
  const store = useAuthProfilesStore()
  const { authProfiles: profiles } = storeToRefs(store)
  const loading = ref(true)
  const busyId = ref<string | null>(null)

  /** Clears the form and the refusal that stood at it. */
  function resetForm(): void {
    list.error.value = null
    card.resetForm()
  }

  const list = useEditableList<AuthProfile, AuthProfileSave>({
    list: profiles,
    create: ({ form }) => api.POST('/api/v1/auth-profiles', { body: toCreateBody(form) }),
    update: (id, { form, clearCertificate }) => api.PUT('/api/v1/auth-profiles/{id}', {
      params: { path: { id } },
      body: toUpdateBody(form, clearCertificate)
    }),
    destroy: id => busyWith(id, () => api.DELETE('/api/v1/auth-profiles/{id}', { params: { path: { id } } })),
    reset: resetForm,
    confirmDelete: card.confirmDelete
  })

  /** Captured sessions arrive disabled and need an explicit approval click. */
  const awaitingApproval = computed(() =>
    profiles.value.filter(profile => profile.origin === 'browser_capture' && !profile.enabled)
  )

  async function busyWith<T>(id: string, request: () => Promise<T>): Promise<T> {
    busyId.value = id
    try {
      return await request()
    } finally {
      busyId.value = null
    }
  }

  async function refresh(): Promise<void> {
    const response = await store.fetchAuthProfiles()
    loading.value = false
    if (!response.data) emit('error', responseError(response))
  }

  /** Creates or, while one is being edited, updates; the saved profile, or `null` when refused. */
  function save(form: AuthProfileForm, clearCertificate = false): Promise<AuthProfile | null> {
    return list.submit({ form, clearCertificate })
  }

  async function setEnabled(id: string, enabled: boolean): Promise<void> {
    const path = enabled ? '/api/v1/auth-profiles/{id}/enable' : '/api/v1/auth-profiles/{id}/disable'
    const response = await busyWith(id, () => api.POST(path, { params: { path: { id } } }))
    if (!response.data) return void emit('error', responseError(response))
    replace(response.data)
  }

  async function test(id: string): Promise<void> {
    const response = await busyWith(id, () => api.POST('/api/v1/auth-profiles/{id}/test', { params: { path: { id } } }))
    if (!response.data) return void emit('error', responseError(response))
    // Reachable but unauthenticated is a real answer, not an error: the scope responded,
    // it just did not accept the credential.
    emit(response.data.authenticated ? 'message' : 'error', response.data.authenticated
      ? String(response.data.status ?? 200)
      : String(response.data.status ?? ''))
  }

  /** Asks, deletes and reports; a refused delete is reported through `emit`, not at the form. */
  async function remove(profile: AuthProfile): Promise<void> {
    const { removed, body } = await list.remove(profile)
    if (removed) return void emit('message', resultMessage(body))
    const refused = list.error.value
    if (refused === null) return
    list.error.value = null
    emit('error', refused)
  }

  function replace(profile: AuthProfile): void {
    profiles.value = profiles.value.map(existing => (existing.id === profile.id ? profile : existing))
  }

  return {
    profiles,
    loading,
    pending: list.pending,
    busyId,
    formError: list.error,
    editingId: list.editingId,
    awaitingApproval,
    refresh,
    edit: list.edit,
    reset: list.reset,
    save,
    setEnabled,
    test,
    remove
  }
}

/**
 * The per-job auth profile selector: "auto" lets the scope decide, "none" deliberately
 * sends nothing, and a profile id pins one. Expired profiles are offered but flagged,
 * because the server refuses a pinned profile that has expired.
 *
 * The list is the shared copy (RD-1560-19), followed on `auth_profile.changed` while a selector
 * lives: a profile created after the page opened is offered without a reload, and a failed first
 * read is filled by the next event or the next selector that mounts.
 */
export function useAuthProfileSelector() {
  const store = useAuthProfilesStore()
  store.keepCurrent()
  const { authProfiles: options } = storeToRefs(store)

  const usable = computed(() => options.value.filter(profile => isUsable(profile)))

  /** Serialises the selector's flat value into the API's tagged selection. */
  function toSelection(value: string): AuthProfileSelection {
    if (value === 'auto' || value === 'none') return { mode: value } as AuthProfileSelection
    return { mode: 'pinned', id: value } as AuthProfileSelection
  }

  /** Flattens the API's tagged selection for a plain select. */
  function fromSelection(selection: AuthProfileSelection | null | undefined): string {
    if (!selection) return 'auto'
    return selection.mode === 'pinned' ? (selection.id ?? 'auto') : selection.mode
  }

  async function assign(downloadId: string, value: string): Promise<boolean> {
    const response = await api.PUT('/api/v1/downloads/{id}/auth-profile', {
      params: { path: { id: downloadId } },
      body: { auth_profile: toSelection(value) }
    })
    return response.data != null
  }

  return { options, usable, toSelection, fromSelection, assign }
}
