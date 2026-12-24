// @vitest-environment node
/**
 * An edit gives back what the form does not show (RD-1650-30): the whole request is compared, and
 * the contract is read, so a field added to `SubscriptionRequest` fails here until the form sends
 * it or the list below says why not.
 */
import { readFileSync } from 'node:fs'
import { dirname, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

import { describe, expect, it } from 'vitest'

import type { Subscription } from '@/api/types'

import { emptyForm, fillForm, formBody } from './subscriptionForm'

const contract = JSON.parse(readFileSync(
  resolve(dirname(fileURLToPath(import.meta.url)), '..', '..', 'openapi.json'), 'utf8'
)) as { components: { schemas: Record<string, { properties: Record<string, unknown> }> } }

/** Every field away from its default, the ones the form has no input for among them. */
const STORED = {
  id: 'sub-1',
  name: 'Night shows',
  url: 'https://example.com/feed',
  kind: 'feed',
  enabled: false,
  mode: 'auto_queue',
  category_id: 'cat-1',
  priority: 'high',
  interval_seconds: 5430,
  filters: {
    title_contains: ['/S0\\d{1,2}/', 'live'],
    title_excludes: ['/a{2,3}/'],
    languages: ['de', 'en'],
    min_duration_seconds: 600,
    max_duration_seconds: 5400,
    published_after: '2026-01-02T03:04:05Z',
    min_height: 1080
  },
  backlog: { mode: 'since', since: '2026-02-03T00:00:00Z' },
  category_map: [{ source_category: '5040', category_id: 'cat-2' }],
  source_categories: ['5040'],
  every_release: true,
  view: 'list',
  autoplay: true,
  card_ratio: '3:2',
  schedule: null,
  script_arguments: [],
  indexer_search: {},
  git_release: {},
  allow_local_network: false,
  created_at: '2026-10-05T10:00:00Z',
  updated_at: '2026-10-05T10:00:00Z'
} as unknown as Subscription

function stored(extra: Record<string, unknown> = {}): Subscription {
  return { ...STORED, ...extra } as Subscription
}

/** The request an edit of `subscription` sends, after `change` touched the form. */
function edited(subscription: Subscription, change: (form: ReturnType<typeof emptyForm>) => void = () => {}) {
  const form = emptyForm()
  fillForm(form, subscription)
  change(form)
  return formBody(form, subscription.script_arguments ?? [], false, subscription)
}

/** What a stored subscription is as a request: without its id, its times and its state. */
function asRequest(subscription: Subscription) {
  const { id: _id, created_at: _created, updated_at: _updated, ...request } = subscription
  return { ...request, indexer_id: null, api_key: null }
}

describe('an edit of a stored subscription', () => {
  it('sends the whole request back unchanged', () => {
    expect(edited(stored())).toEqual(asRequest(stored()))
  })

  it('sends an indexer and a git-release subscription back unchanged', () => {
    const indexer = stored({
      kind: 'indexer', view: 'cards',
      indexer_search: { query: 'show', max_age_days: 14, hide_passworded: true, pretime: 1 }
    })
    expect(edited(indexer)).toEqual(asRequest(indexer))
    const release = stored({
      kind: 'git_release',
      git_release: {
        forge: 'gitlab', asset_patterns: ['app,x64*.deb', '*.rpm'], platforms: ['linux'], architectures: ['x86_64'],
        prereleases: true, source_archives: true
      }
    })
    expect(edited(release)).toEqual(asRequest(release))
  })

  it('knows every field of the contract', () => {
    // Only the dialog about a moved address sends it (RD-1650-08).
    const elsewhere = ['clear_api_key']
    const body = edited(stored())
    const missing = (schema: string, sent: object) =>
      Object.keys(contract.components.schemas[schema]!.properties).filter(key => !(key in sent) && !elsewhere.includes(key))
    expect(missing('SubscriptionRequest', body)).toEqual([])
    expect(missing('SubscriptionFilters', body.filters!)).toEqual([])
  })

  it('keeps the rest when one shown field changes', () => {
    const body = edited(stored(), form => {
      form.name = 'Day shows'
      form.titleContains = 'day'
      form.intervalMinutes = 30
    })
    expect(body).toEqual({
      ...asRequest(stored()),
      name: 'Day shows',
      interval_seconds: 1800,
      filters: { ...STORED.filters, title_contains: ['day'] }
    })
  })

  it('replaces a first check from a date once another choice is made', () => {
    expect(edited(stored(), form => { form.backlog = 'from_now' }).backlog).toEqual({ mode: 'from_now' })
  })

  it('leaves the reach of the entries as it is stored, and an older answer without it allowed', () => {
    expect(edited(stored({ allow_local_network: true }))).toHaveProperty('allow_local_network', true)
    expect(edited(stored({ allow_local_network: undefined }))).toHaveProperty('allow_local_network', true)
    expect(edited(stored(), form => { form.reach = 'on' })).toHaveProperty('allow_local_network', true)
  })

  it('leaves a switched-off one off and a switched-on one on', () => {
    expect(edited(stored({ enabled: false })).enabled).toBe(false)
    expect(edited(stored({ enabled: true })).enabled).toBe(true)
  })
})

describe('a new subscription', () => {
  it('is switched on and carries no filter the form does not show', () => {
    const body = formBody(emptyForm(), null, false)
    expect(body.enabled).toBe(true)
    // Left to the service, which decides by the address (RD-1660-04).
    expect(body).toHaveProperty('allow_local_network', null)
    expect(body.filters).toEqual({
      title_contains: [], title_excludes: [], languages: [], min_duration_seconds: null,
      max_duration_seconds: null, published_after: null, min_height: null
    })
  })
})
