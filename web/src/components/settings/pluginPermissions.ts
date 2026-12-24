/**
 * How a plugin's claims read in the update list and the install preview (RD-160-09, RD-1650-29).
 *
 * Takes the component's `t` rather than importing the i18n instance, so it stays a plain function
 * the tests call without mounting anything.
 */
import type { PluginClaims } from '@/api/pluginRepositories'

type Translate = (key: string, named: Record<string, unknown>) => string

/**
 * A claim as the service writes it. Some carry a detail worth showing in full:
 * `secrets:<reference>` names the one credential the plugin may expand, `net_stream:<ports>` the
 * ports it may dial, and `secret:<reference>:<host>` where a credential is sent. The rest are
 * fixed names.
 */
export function capabilityLabel(t: Translate, capability: string): string {
  const [name, detail = ''] = capability.split(/:(.*)/s)
  switch (name) {
    case 'secrets': return t('plugins.capability.secret', { reference: detail })
    case 'net_stream': return t('plugins.capability.net_stream', { ports: detail })
    case 'account': return t('plugins.capability.account', { provider: detail })
    case 'secret': {
      const [reference, host] = detail.split(/:(.*)/s)
      return t('plugins.capability.secret_host', { reference, host })
    }
    case 'cookies': return detail ? t('plugins.capability.cookies_host', { host: detail }) : t('plugins.capability.cookies', {})
    case 'link_key': return t('plugins.capability.link_key', { host: detail })
    default: return t(`plugins.capability.${name}`, {})
  }
}

/** One kind of claim with its entries, each as the person reads it. */
export interface ClaimGroup {
  kind: keyof PluginClaims
  label: string
  entries: string[]
}

/** The kinds in the order they are shown, each with its label and how its entries read. */
const KINDS: { kind: keyof PluginClaims, label: string, named?: boolean }[] = [
  { kind: 'granted', label: 'plugins.preview.permissions', named: true },
  { kind: 'kind_access', label: 'plugins.preview.kind_access', named: true },
  { kind: 'links', label: 'plugins.preview.links' },
  { kind: 'http_domains', label: 'plugins.preview.domains' },
  { kind: 'stream_hosts', label: 'plugins.preview.stream_hosts' },
  { kind: 'download_domains', label: 'plugins.preview.download_domains' },
  { kind: 'credentials', label: 'plugins.preview.credentials', named: true }
]

/** A link pattern as it is; the two entries that are no address in words. */
function linkLabel(t: Translate, entry: string): string {
  if (entry === '*') return t('plugins.capability.any_link', {})
  return entry === 'generic' ? t('plugins.capability.generic_links', {}) : entry
}

/** The kinds that hold anything: claims translated, addresses as they are. */
export function claimGroups(t: Translate, claims: PluginClaims | null | undefined): ClaimGroup[] {
  if (!claims) return []
  return KINDS.map(({ kind, label, named }) => ({
    kind,
    label: t(label, {}),
    entries: (claims[kind] ?? []).map(entry => {
      if (named) return capabilityLabel(t, entry)
      return kind === 'links' ? linkLabel(t, entry) : entry
    })
  })).filter(group => group.entries.length > 0)
}
