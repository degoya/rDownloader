import { computed, ref } from 'vue'

import { api, responseError, resultMessage } from '@/api/client'
import type { ConfirmOptions } from '@/composables/useConfirm'
import { useEditableList } from '@/composables/useEditableList'
import { trimmed } from '@/utils/values'
import type {
  CreateRemoteCredential,
  RemoteAuthMode,
  RemoteCredential,
  RemoteProtocol,
  SshHostKey,
  UpdateRemoteCredential
} from '@/api/types'

/** Editable shape of the login form; credentials are write-only and never read back. */
export interface RemoteCredentialForm {
  name: string
  protocol: RemoteProtocol
  host: string
  /** Empty means "use the protocol default", which the server fills in. */
  port: number | null
  username: string
  auth_mode: RemoteAuthMode
  passive: boolean
  secret: string
  private_key: string
  passphrase: string
  enabled: boolean
}

/** Default port per protocol, mirroring `RemoteProtocol::default_port`. */
export const DEFAULT_PORTS: Record<RemoteProtocol, number> = {
  ftp: 21,
  ftps: 21,
  ftps_implicit: 990,
  sftp: 22,
  webdav: 443
}

/** Which authentication methods each protocol accepts, mirroring `is_valid_for`. */
export function authModesFor(protocol: RemoteProtocol): RemoteAuthMode[] {
  // Keys and agents are SSH concepts; FTP has no equivalent.
  return protocol === 'sftp'
    ? ['password', 'private_key', 'agent']
    : ['anonymous', 'password']
}

export function emptyForm(): RemoteCredentialForm {
  return {
    name: '',
    protocol: 'ftp',
    host: '',
    port: null,
    username: '',
    auth_mode: 'password',
    passive: true,
    secret: '',
    private_key: '',
    passphrase: '',
    enabled: true
  }
}

/** Fills the form from a stored login. Credential fields stay blank by design. */
export function formFor(credential: RemoteCredential): RemoteCredentialForm {
  return {
    name: credential.name,
    protocol: credential.protocol,
    host: credential.host,
    // Only show a port that differs from the default, so the field reads as "default".
    port: credential.port === DEFAULT_PORTS[credential.protocol] ? null : credential.port,
    username: credential.username ?? '',
    auth_mode: credential.auth_mode,
    passive: credential.passive ?? true,
    secret: '',
    private_key: '',
    passphrase: '',
    enabled: credential.enabled
  }
}

/** The number field hands an emptied port over as `undefined`; that is the default too. */
function portOf(form: RemoteCredentialForm): number | null {
  const port = form.port
  return typeof port === 'number' && Number.isInteger(port) && port > 0 && port <= 65535 ? port : null
}

export function toCreateBody(form: RemoteCredentialForm): CreateRemoteCredential {
  const usesPassword = form.auth_mode === 'password'
  const usesKey = form.auth_mode === 'private_key'
  return {
    name: form.name.trim(),
    protocol: form.protocol,
    host: form.host.trim(),
    port: portOf(form),
    // Anonymous FTP has a fixed user name the server supplies.
    username: form.auth_mode === 'anonymous' ? null : trimmed(form.username),
    auth_mode: form.auth_mode,
    passive: form.passive,
    secret: usesPassword ? trimmed(form.secret) : null,
    private_key: usesKey ? trimmed(form.private_key) : null,
    passphrase: usesKey ? trimmed(form.passphrase) : null,
    enabled: form.enabled
  }
}

export function toUpdateBody(
  form: RemoteCredentialForm,
  clearPrivateKey: boolean
): UpdateRemoteCredential {
  return { ...toCreateBody(form), clear_private_key: clearPrivateKey }
}

/** The host as the server stores it: lowercase, without a trailing dot, a URL's host part. */
function normalizedHost(value: string): string {
  const host = value.trim()
  if (host.includes('://')) {
    try {
      return new URL(host).hostname.replace(/\.$/, '').toLowerCase()
    } catch {
      return host.toLowerCase()
    }
  }
  return host.replace(/\.$/, '').toLowerCase()
}

/**
 * Whether the form still names the server the stored credentials were typed for: protocol,
 * host and port, as the server's `same_server` compares them (RD-1200-06).
 */
export function sameServer(form: RemoteCredentialForm, stored: RemoteCredential): boolean {
  return stored.protocol === form.protocol
    && stored.host === normalizedHost(form.host)
    && stored.port === (portOf(form) ?? DEFAULT_PORTS[form.protocol])
}

/**
 * A stored password or key the form's new server drops: the page says so and asks for it again,
 * as the server refuses the save without it (`remote.secret_host_changed`).
 */
export function dropsCredentialForServer(form: RemoteCredentialForm, stored: RemoteCredential | null): boolean {
  if (!stored || stored.auth_mode !== form.auth_mode || sameServer(form, stored)) return false
  if (form.auth_mode === 'password') return stored.has_secret
  if (form.auth_mode === 'private_key') return stored.has_key
  return false
}

/** Human-readable endpoint, matching how a link is matched against it. */
export function endpointLabel(credential: RemoteCredential): string {
  const port = credential.port === DEFAULT_PORTS[credential.protocol] ? '' : `:${credential.port}`
  const user = credential.username ? `${credential.username}@` : ''
  return `${user}${credential.host}${port}`
}

/** Stable identity of one trusted host key, used as a list key and for removal. */
export function hostKeyId(key: SshHostKey): string {
  return `${key.host}:${key.port}:${key.algorithm}`
}

/** What one save sends: the form, and on an edit whether the stored private key goes. */
interface RemoteCredentialSave {
  form: RemoteCredentialForm
  clearPrivateKey: boolean
}

/**
 * CRUD state for the remote logins settings card, the list edited through `useEditableList`
 * (RD-1560-36) so the form is left the moment the login it shows is deleted. The card keeps its
 * form; it hands over how to clear it and how to ask before a delete. Every failure and every
 * success goes out through `emit`, a refused save included.
 */
export function useRemoteCredentials(
  emit: (event: 'message' | 'error', text: string) => void,
  card: { resetForm: () => void, confirmDelete: (credential: RemoteCredential) => ConfirmOptions }
) {
  const credentials = ref<RemoteCredential[]>([])
  const hostKeys = ref<SshHostKey[]>([])
  const loading = ref(true)
  const trusting = ref(false)
  const busyId = ref<string | null>(null)

  const list = useEditableList<RemoteCredential, RemoteCredentialSave>({
    list: credentials,
    create: ({ form }) => api.POST('/api/v1/remote-credentials', { body: toCreateBody(form) }),
    update: (id, { form, clearPrivateKey }) => api.PUT('/api/v1/remote-credentials/{id}', {
      params: { path: { id } },
      body: toUpdateBody(form, clearPrivateKey)
    }),
    destroy: id => busyWith(id, () => api.DELETE('/api/v1/remote-credentials/{id}', { params: { path: { id } } })),
    reset: card.resetForm,
    confirmDelete: card.confirmDelete
  })
  /** A save, a delete or a host key confirmation on its way. */
  const pending = computed(() => list.pending.value || trusting.value)

  /** Logins that cannot be used until something is supplied or fixed. */
  const incomplete = computed(() =>
    credentials.value.filter(
      credential =>
        (credential.auth_mode === 'password' && !credential.has_secret) ||
        (credential.auth_mode === 'private_key' && !credential.has_key)
    )
  )

  async function busyWith<T>(id: string, request: () => Promise<T>): Promise<T> {
    busyId.value = id
    try {
      return await request()
    } finally {
      busyId.value = null
    }
  }

  /** Hands the failure `useEditableList` kept over to the card's one channel. */
  function relayError(): void {
    const failure = list.error.value
    if (failure === null) return
    list.error.value = null
    emit('error', failure)
  }

  async function refresh(): Promise<void> {
    const [listed, keys] = await Promise.all([
      api.GET('/api/v1/remote-credentials'),
      api.GET('/api/v1/remote-credentials/ssh-hosts')
    ])
    loading.value = false
    if (!listed.data) return void emit('error', responseError(listed))
    credentials.value = listed.data
    hostKeys.value = keys.data ?? []
  }

  /** Creates or, while one is being edited, updates; `false` when refused. */
  async function save(form: RemoteCredentialForm, clearPrivateKey = false): Promise<boolean> {
    const saved = await list.submit({ form, clearPrivateKey })
    if (!saved) relayError()
    return saved !== null
  }

  /**
   * Runs the live check. A failure is an answer rather than an error, and the most common
   * one — an unconfirmed SSH host key — carries the fingerprint the user then confirms, so
   * the caller gets the code and parameters rather than a flattened string.
   */
  async function test(id: string): Promise<{ code: string; params: Record<string, string> } | null> {
    const response = await busyWith(id, () => api.POST('/api/v1/remote-credentials/{id}/test', {
      params: { path: { id } }
    }))
    if (!response.data) {
      emit('error', responseError(response))
      return null
    }
    if (response.data.authenticated) {
      emit('message', 'ok')
      return null
    }
    return { code: response.data.code ?? '', params: response.data.params ?? {} }
  }

  /** Asks, deletes and reports. */
  async function remove(credential: RemoteCredential): Promise<void> {
    const { removed, body } = await list.remove(credential)
    if (removed) emit('message', resultMessage(body))
    else relayError()
  }

  /** Confirms one host key. The fingerprint is required, never inferred. */
  async function trustHostKey(key: {
    host: string
    port: number
    algorithm: string
    fingerprint: string
  }): Promise<boolean> {
    trusting.value = true
    const response = await api.POST('/api/v1/remote-credentials/ssh-hosts', { body: key })
    trusting.value = false
    if (!response.data) {
      emit('error', responseError(response))
      return false
    }
    emit('message', resultMessage(response.data))
    await refresh()
    return true
  }

  async function forgetHostKey(key: SshHostKey): Promise<void> {
    busyId.value = hostKeyId(key)
    const response = await api.DELETE(
      '/api/v1/remote-credentials/ssh-hosts/{host}/{port}/{algorithm}',
      { params: { path: { host: key.host, port: key.port, algorithm: key.algorithm } } }
    )
    busyId.value = null
    if (!response.data) return void emit('error', responseError(response))
    hostKeys.value = hostKeys.value.filter(existing => hostKeyId(existing) !== hostKeyId(key))
    emit('message', resultMessage(response.data))
  }

  return {
    credentials,
    hostKeys,
    loading,
    pending,
    busyId,
    incomplete,
    editingId: list.editingId,
    refresh,
    edit: list.edit,
    reset: list.reset,
    save,
    test,
    remove,
    trustHostKey,
    forgetHostKey
  }
}
