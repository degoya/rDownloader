/** RD-1650-24: the tab stays silent only where the service is sure to push; a case per condition. */
import { describe, expect, it } from 'vitest'

import type { NotificationEvent } from '@/api/types'

import { pushDelivers, type PushFacts } from './pushDelivery'

const RULE = { enabled: true, target_id: 't1', events: [] as NotificationEvent[], category_id: null, min_severity: 'info' as const }
const TARGET = { id: 't1', enabled: true, kind: 'web_push' as const }
const facts = (overrides: Partial<PushFacts> = {}): PushFacts => ({ device: [], targets: [TARGET], rules: [RULE], quiet: false, ...overrides })

const CASES: [string, NotificationEvent, Partial<PushFacts>, boolean][] = [
  ['the rule and the device take everything', 'package_failed', {}, true],
  ['the device chose the event', 'package_failed', { device: ['package_failed'] }, true],
  ['the device chose others', 'package_failed', { device: ['package_completed'] }, false],
  ['the device is not subscribed', 'package_failed', { device: null }, false],
  ['an opt-in event is in no rule', 'queue_finished', {}, false],
  ['an opt-in event is only ticked at the device', 'queue_finished', { device: ['queue_finished'] }, false],
  ['an opt-in event is ticked in the rule', 'queue_finished', { rules: [{ ...RULE, events: ['queue_finished'] }] }, true],
  ['the rule lists other events', 'package_failed', { rules: [{ ...RULE, events: ['package_completed'] }] }, false],
  ['the rule is off', 'package_failed', { rules: [{ ...RULE, enabled: false }] }, false],
  ['the rule is gone', 'package_failed', { rules: [] }, false],
  ['the rule takes one category, which the tab does not know', 'package_failed', { rules: [{ ...RULE, category_id: 'c1' }] }, false],
  ['an error passes the rule for errors only', 'package_failed', { rules: [{ ...RULE, min_severity: 'error' }] }, true],
  ['another event may stay below the rule\'s minimum', 'package_completed', { rules: [{ ...RULE, min_severity: 'warning' }] }, false],
  ['the target is off', 'package_failed', { targets: [{ ...TARGET, enabled: false }] }, false],
  ['the rule leads to a target of another kind', 'package_failed', { targets: [{ ...TARGET, kind: 'webhook' }] }, false],
  ['a second rule sends it', 'package_failed', { rules: [{ ...RULE, enabled: false }, RULE] }, true],
  ['quiet hours: the summary reaches a device that takes everything', 'package_failed', { quiet: true }, true],
  ['quiet hours: the summary may go under an event the device left out', 'package_failed', { device: ['package_failed'], quiet: true }, false],
  ['quiet hours are unread for a device with a choice', 'package_failed', { device: ['package_failed'], quiet: null }, false],
  ['the rules are unread', 'package_failed', { rules: null }, false],
  ['the targets are unread', 'package_failed', { targets: null }, false]
]

describe('pushDelivers', () => {
  it.each(CASES)('%s (%s)', (_name, event, overrides, expected) => {
    expect(pushDelivers(event, facts(overrides))).toBe(expected)
  })
})
