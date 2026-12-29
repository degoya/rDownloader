/**
 * What a package is to the queue (RD-1730-06): at work, waiting at a place in the order the
 * service starts packages in, or held for a reason that is known, and then without a place.
 */
import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { apiClientMock, eventStreamMock, toastMock } from '@/test/mocks'

import type { Category, Download, DownloadPackage } from '@/api/types'
import type { QueueGroup } from '@/composables/useQueueSelection'
import { useTransfersStore } from '@/stores/transfers'

import { packageQueueStates, usePackageQueue, type PackageQueueState } from './usePackageQueue'

vi.mock('@/api/client', () => apiClientMock({}))
vi.mock('@/composables/useEventStream', () => eventStreamMock())
vi.mock('@nuxt/ui/composables', () => toastMock())

/** Monday 2026-12-28, 12:00 UTC. */
const NOW = Date.parse('2026-12-28T12:00:00Z')
const LATER = '2026-12-28T13:00:00Z'
const EARLIER = '2026-12-28T11:00:00Z'
const NIGHT = { windows: [{ days: 127, start_minute: 22 * 60, end_minute: 6 * 60 }], ignore_schedule_pause: false }

function pkg(id: string, extra: Record<string, unknown> = {}): DownloadPackage {
  return { id, name: id, priority: 'normal', category_id: null, ...extra } as unknown as DownloadPackage
}

/** The files of `id`, one per state. */
function files(id: string, ...states: string[]): Download[] {
  return states.map((state, index) => ({ id: `${id}-${index}`, package_id: id, state }) as unknown as Download)
}

function states(packages: DownloadPackage[], downloads: Download[], extra: Partial<Parameters<typeof packageQueueStates>[0]> = {}): Record<string, PackageQueueState> {
  return packageQueueStates({
    packages, downloads, categories: [], accountWaits: {}, queuePaused: false, schedulePaused: false, timezone: 'UTC', now: NOW, ...extra
  })
}

const held = (reason: string, until: string | null = null) => ({ kind: 'held', reason, until })

describe('packageQueueStates', () => {
  it('counts the waiting packages in the order of the list, whatever the files\' order', () => {
    const result = states(
      [pkg('urgent', { priority: 'high' }), pkg('running'), pkg('next'), pkg('last', { priority: 'low' })],
      [...files('last', 'queued'), ...files('next', 'completed', 'queued'), ...files('running', 'downloading', 'queued'), ...files('urgent', 'queued')]
    )
    expect(result).toEqual({
      urgent: { kind: 'waiting', place: 1, waiting: 3 },
      running: { kind: 'loading' },
      next: { kind: 'waiting', place: 2, waiting: 3 },
      last: { kind: 'waiting', place: 3, waiting: 3 }
    })
  })

  it('tells fetching from checking and unpacking', () => {
    const result = states([pkg('a'), pkg('b'), pkg('c')], [...files('a', 'verifying', 'resolving'), ...files('b', 'extracting', 'queued'), ...files('c', 'repairing')])
    expect(Object.values(result).map(state => state.kind)).toEqual(['loading', 'working', 'working'])
  })

  it('gives a held package its reason and its place to the next one', () => {
    const result = states(
      [pkg('paused'), pkg('later', { start_after: LATER }), pkg('due', { start_after: EARLIER }), pkg('night', { download_window: NIGHT }), pkg('free')],
      ['paused', 'later', 'due', 'night', 'free'].flatMap(id => files(id, id === 'paused' ? 'paused' : 'queued'))
    )
    expect(result).toEqual({
      paused: held('paused'),
      later: held('start_after', LATER),
      due: { kind: 'waiting', place: 1, waiting: 2 },
      night: held('window'),
      free: { kind: 'waiting', place: 2, waiting: 2 }
    })
  })

  it('follows the window of the package\'s category', () => {
    const categories = [{ id: 'films', download_window: NIGHT }] as unknown as Category[]
    expect(states([pkg('a', { category_id: 'films' })], files('a', 'queued'), { categories }).a).toEqual(held('window'))
  })

  it('names the schedule\'s pause, except for a package that ignores it', () => {
    const result = states(
      [pkg('a'), pkg('b', { download_window: { windows: [], ignore_schedule_pause: true } })],
      [...files('a', 'queued'), ...files('b', 'queued')],
      { schedulePaused: true }
    )
    expect(result.a).toEqual(held('schedule'))
    expect(result.b).toEqual({ kind: 'waiting', place: 1, waiting: 1 })
  })

  it('has no places while the whole queue is paused, and still says what runs', () => {
    const result = states([pkg('a'), pkg('b')], [...files('a', 'queued'), ...files('b', 'downloading')], { queuePaused: true })
    expect(result).toEqual({ a: held('queue_paused'), b: { kind: 'loading' } })
  })

  it('names the next attempt only when every waiting file has to wait for one', () => {
    const [soon, late, queued] = files('a', 'retry_wait', 'retry_wait', 'queued') as [Download, Download, Download]
    soon.next_retry_at = '2026-12-28T12:30:00Z'
    late.next_retry_at = LATER
    expect(states([pkg('a')], [late, soon]).a).toEqual(held('retry', '2026-12-28T12:30:00Z'))
    expect(states([pkg('a')], [late, soon, queued]).a).toEqual({ kind: 'waiting', place: 1, waiting: 1 })
    // Its time has come: the pass offers it a place again.
    expect(states([pkg('a')], [soon], { now: Date.parse(LATER) }).a?.kind).toBe('waiting')
  })

  it('names the hoster whose accounts are all at their limit', () => {
    const accountWaits = { 'a-0': { host: 'one.example', until: LATER }, 'a-1': { host: 'two.example', until: '2026-12-28T12:10:00Z' } }
    expect(states([pkg('a')], files('a', 'queued', 'queued'), { accountWaits }).a)
      .toEqual({ ...held('accounts', '2026-12-28T12:10:00Z'), host: 'two.example' })
    expect(states([pkg('a')], files('a', 'queued', 'queued', 'queued'), { accountWaits }).a?.kind).toBe('waiting')
  })

  it('says nothing about a package that is done, failed or empty', () => {
    expect(states([pkg('a'), pkg('b'), pkg('c')], [...files('a', 'completed', 'skipped'), ...files('b', 'completed', 'failed', 'blocked')])).toEqual({})
  })
})

describe('Active first', () => {
  beforeEach(() => {
    localStorage.clear()
    setActivePinia(createPinia())
  })

  function queue() {
    const store = useTransfersStore()
    store.packages = [pkg('a'), pkg('b'), pkg('c'), pkg('d')]
    store.downloads = [...files('a', 'queued'), ...files('b', 'downloading'), ...files('c', 'queued'), ...files('d', 'verifying')]
    const groups = store.packages.map(entry => ({ package: entry, downloads: [] })) as QueueGroup[]
    return { groups, ...usePackageQueue(() => []) }
  }
  const ids = (groups: QueueGroup[]) => groups.map(group => group.package.id)

  it('is off by default: the very list the view had', () => {
    const { groups, arrange } = queue()
    expect(arrange(groups)).toBe(groups)
  })

  it('lifts the packages at work, keeps the rest in order and changes no place', () => {
    const { groups, arrange, activeFirst, states: current } = queue()
    activeFirst.value = true
    expect(ids(arrange(groups))).toEqual(['b', 'd', 'a', 'c'])
    expect(current.value.a).toEqual({ kind: 'waiting', place: 1, waiting: 2 })
    expect(current.value.c).toEqual({ kind: 'waiting', place: 2, waiting: 2 })
    expect(useTransfersStore().packages.map(entry => entry.id)).toEqual(['a', 'b', 'c', 'd'])
  })
})
