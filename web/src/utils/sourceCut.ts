import type { Subscription, SubscriptionRun } from '@/api/types'

/**
 * Matches `MAX_PLAYLIST_ENTRIES` in `crates/rd-media/src/probe.rs` and `MAX_LISTING_LINKS` in
 * `crates/rd-subscription/src/rule_adapter.rs`: the most one check reads of such a source.
 */
export const SOURCE_LIMIT = 200

const LIMITED_KINDS: readonly Subscription['kind'][] = ['media', 'site_rule']

/**
 * Whether the source of a subscription holds more than a check reads of it (RD-1640-08).
 *
 * A cut check counts one entry more than it read (`PollOutcome::found`), so a source of exactly
 * the limit is not taken for one. A failed check says nothing either way.
 */
export function sourceCut(kind: Subscription['kind'], run: Pick<SubscriptionRun, 'found' | 'error'> | undefined): boolean {
  return LIMITED_KINDS.includes(kind) && !!run && !run.error && run.found > SOURCE_LIMIT
}
