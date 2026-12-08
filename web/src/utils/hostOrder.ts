/**
 * The order per hoster (RD-1540-03): which accounts a hoster's links are offered to first. A row
 * names a hoster and its accounts in order; an account the row leaves out follows in the account
 * list's order. Only a hoster at least two active accounts cover can be given a row: with one
 * there is nothing to order.
 */
import type { Account } from '@/api/types'

/** A hoster as the service keys the rows: lower case, without `www.`. */
export function hostKey(host: string): string {
  const lower = host.trim().toLowerCase()
  return lower.startsWith('www.') ? lower.slice(4) : lower
}

/** Whether a catalogue lists `host`, itself or as a subdomain of one of its hosters. */
function listed(catalogue: readonly string[], host: string): boolean {
  return catalogue.some((hoster) => {
    const key = hostKey(hoster)
    return host === key || host.endsWith(`.${key}`)
  })
}

/** The active accounts whose catalogue lists `host`, in the account list's order. */
export function coveringAccounts(
  accounts: readonly Account[],
  catalogues: Readonly<Record<string, readonly string[]>>,
  host: string
): Account[] {
  const key = hostKey(host)
  return accounts.filter(account => account.enabled && listed(catalogues[account.id] ?? [], key))
}

/** The hosters at least two active accounts cover and no row names yet, sorted. */
export function offeredHosters(
  accounts: readonly Account[],
  catalogues: Readonly<Record<string, readonly string[]>>,
  rows: readonly string[]
): string[] {
  const taken = new Set(rows.map(hostKey))
  const hosts = new Set<string>()
  for (const account of accounts) {
    if (!account.enabled) continue
    for (const hoster of catalogues[account.id] ?? []) hosts.add(hostKey(hoster))
  }
  return [...hosts]
    .filter(host => host !== '' && !taken.has(host) && coveringAccounts(accounts, catalogues, host).length >= 2)
    .sort()
}

/**
 * A row's accounts as they are tried: the ones it names that still exist and cover the hoster,
 * in its order, then the other covering accounts in the list's order. A deleted account drops out.
 */
export function rowAccounts(named: readonly string[], covering: readonly Account[]): Account[] {
  const byId = new Map(covering.map(account => [account.id, account]))
  const first = named.flatMap(id => byId.get(id) ?? [])
  return [...first, ...covering.filter(account => !named.includes(account.id))]
}

/** `ids` with the entry at `index` moved one step up (`-1`) or down (`1`); unchanged at an end. */
export function moved(ids: readonly string[], index: number, step: -1 | 1): string[] {
  const to = index + step
  if (index < 0 || index >= ids.length || to < 0 || to >= ids.length) return [...ids]
  const next = [...ids]
  const [id] = next.splice(index, 1)
  next.splice(to, 0, id!)
  return next
}
