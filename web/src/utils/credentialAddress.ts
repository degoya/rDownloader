/**
 * Whether two addresses are the same for a stored credential, as the server's
 * `rd_api_core::credential_address` compares them (RD-1650-08): scheme, host and port, in any
 * spelling. A credential is kept only for the address it was entered for; the forms ask for it
 * again when that changes, before the server refuses the save with `credentials.address_changed`.
 */

/** Whether two URLs name the same server; text that is no URL names none yet. */
export function sameServer(stored: string, entered: string): boolean {
  const before = serverOf(stored)
  return before !== null && before === serverOf(entered)
}

/** Whether two bare hosts, as a server form takes them, are the same one. */
export function sameHost(stored: string, entered: string): boolean {
  return normalizedHost(stored) === normalizedHost(entered)
}

/** The parts of a notification target that decide where its secret belongs. */
interface NotificationAddress {
  kind: string
  endpoint?: string | null
  config?: unknown
}

const SMTP_PORTS: Record<string, number> = { tls: 465, none: 25, starttls: 587 }

/**
 * The same for a notification target, per kind: a mail server with its encryption, a plugin and
 * the server written into its address. A webhook's secret only signs and an apprise address is
 * the secret itself, so only another kind moves those.
 */
export function sameNotificationAddress(stored: NotificationAddress, entered: NotificationAddress): boolean {
  if (stored.kind !== entered.kind) return false
  const before = (stored.config ?? {}) as Record<string, unknown>
  const after = (entered.config ?? {}) as Record<string, unknown>
  if (entered.kind === 'smtp') {
    return encryption(before) === encryption(after)
      && (before.port ?? SMTP_PORTS[encryption(before)]) === (after.port ?? SMTP_PORTS[encryption(after)])
      && sameHost(stored.endpoint ?? '', entered.endpoint ?? '')
  }
  if (entered.kind === 'plugin') {
    return (before.plugin_id ?? '') === (after.plugin_id ?? '')
      && webServerOf(stored.endpoint ?? '') === webServerOf(entered.endpoint ?? '')
  }
  return true
}

function encryption(config: Record<string, unknown>): string {
  return config.tls === 'tls' || config.tls === 'none' ? config.tls : 'starttls'
}

/** `scheme//host:port`; `URL` lowers the case and drops a default port. */
function serverOf(value: string): string | null {
  try {
    const url = new URL(value.trim())
    return `${url.protocol}//${withoutDot(url.hostname)}:${url.port}`
  } catch {
    return null
  }
}

function webServerOf(value: string): string | null {
  return /^https?:/i.test(value.trim()) ? serverOf(value) : null
}

function normalizedHost(value: string): string {
  const host = withoutDot(value.trim())
  try {
    const bare = host.includes(':') && !host.startsWith('[') ? `[${host}]` : host
    return withoutDot(new URL(`http://${bare}`).hostname)
  } catch {
    return host.toLowerCase()
  }
}

function withoutDot(host: string): string {
  return host.replace(/\.+$/, '')
}
