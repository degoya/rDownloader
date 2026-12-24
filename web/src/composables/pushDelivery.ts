/**
 * Whether push brings a message to this browser, as the service decides it (RD-1650-24):
 * `NotificationRule::matches`, the delivery sweep and `WebPushSubscription::wants`. Only a sure
 * yes keeps the tab's own notification away; whatever is unread or depends on something the tab
 * does not know, such as the package's category, is a no — twice is better than never.
 */
import type { NotificationEvent } from '@/api/types'
import type { components } from '@/api/schema'
import { OPT_IN_EVENTS } from '@/components/notifications/notificationEvents'

type Rule = Pick<components['schemas']['NotificationRule'], 'enabled' | 'target_id' | 'events' | 'category_id' | 'min_severity'>
type Target = Pick<components['schemas']['NotificationTarget'], 'id' | 'enabled' | 'kind'>

export interface PushFacts {
  /** The events this browser chose, empty for all; `null` without a subscription the service knows. */
  device: readonly NotificationEvent[] | null
  /** `null` when they could not be read. */
  targets: readonly Target[] | null
  rules: readonly Rule[] | null
  /** Whether quiet hours hold messages back now; `null` when that could not be read. */
  quiet: boolean | null
}

function ruleSends(rule: Rule, event: NotificationEvent): boolean {
  if (!rule.enabled || rule.category_id) return false
  if (rule.events.length ? !rule.events.includes(event) : OPT_IN_EVENTS.includes(event)) return false
  // `package_failed` is an error and passes every minimum; the API names no other event's severity.
  return rule.min_severity === 'info' || event === 'package_failed'
}

export function pushDelivers(event: NotificationEvent, { device, targets, rules, quiet }: PushFacts): boolean {
  if (!device || !targets || !rules) return false
  if (device.length && !device.includes(event)) return false
  // What quiet hours held goes out as one summary under the gravest event's name, which a browser
  // with a choice of its own may have left out.
  if (device.length && quiet !== false) return false
  const pushing = new Set(targets.filter(target => target.enabled && target.kind === 'web_push').map(target => target.id))
  return rules.some(rule => pushing.has(rule.target_id) && ruleSends(rule, event))
}
