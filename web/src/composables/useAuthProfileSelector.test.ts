/**
 * The per-job auth profile selector reads the shared copy and follows `auth_profile.changed`
 * (RD-1560-19): it used to read once per page load and never again, so a profile created later
 * was missing until a reload, and a failed first read left the selector empty for good.
 */
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { apiClientMock, eventStreamMock } from '@/test/mocks'
import { effectScope } from 'vue'

import { api } from '@/api/client'

import { useAuthProfileSelector } from './useAuthProfiles'

vi.mock('@/api/client', () => apiClientMock())

/** The handlers of every live subscription, by event name. */
const handlers = new Map<string, Set<(event: MessageEvent) => void>>()
vi.mock('@/composables/useEventStream', () => eventStreamMock({
  subscribeEvents: vi.fn((named: Record<string, (event: MessageEvent) => void>) => {
    for (const [name, handler] of Object.entries(named)) {
      if (!handlers.has(name)) handlers.set(name, new Set())
      handlers.get(name)?.add(handler)
    }
    return () => {
      for (const [name, handler] of Object.entries(named)) handlers.get(name)?.delete(handler)
    }
  })
}))

function emit(name: string): void {
  for (const handler of handlers.get(name) ?? []) handler(new MessageEvent(name, { data: '{}' }))
}

function profile(id: string) {
  return { id, name: id, host: `${id}.example`, path_prefix: null, include_subdomains: true, method: 'cookies', enabled: true, expires_at: null }
}

const PATH = '/api/v1/auth-profiles'
const reads = () => vi.mocked(api.GET).mock.calls.filter(call => (call as unknown[])[0] === PATH).length

describe('useAuthProfileSelector', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
    handlers.clear()
    vi.mocked(api.GET).mockReset()
    vi.useFakeTimers()
  })

  afterEach(() => {
    vi.useRealTimers()
  })

  it('offers a profile created after it mounted, without a reload', async () => {
    let answer = [profile('first')]
    vi.mocked(api.GET).mockImplementation((async () => ({ data: answer })) as never)
    const scope = effectScope()
    const selector = scope.run(() => useAuthProfileSelector())
    await vi.runAllTimersAsync()
    expect(selector?.usable.value.map(entry => entry.id)).toEqual(['first'])

    answer = [profile('first'), profile('second')]
    emit('auth_profile.changed')
    await vi.runAllTimersAsync()

    expect(selector?.usable.value.map(entry => entry.id)).toEqual(['first', 'second'])
    scope.stop()
  })

  it('fills the selector on the next event after a failed first read', async () => {
    vi.mocked(api.GET).mockResolvedValueOnce({ error: { code: 'network.unreachable' } } as never)
    const scope = effectScope()
    const selector = scope.run(() => useAuthProfileSelector())
    await vi.runAllTimersAsync()
    expect(selector?.usable.value).toEqual([])

    vi.mocked(api.GET).mockResolvedValue({ data: [profile('later')] } as never)
    emit('auth_profile.changed')
    await vi.runAllTimersAsync()

    expect(selector?.usable.value.map(entry => entry.id)).toEqual(['later'])
    scope.stop()
  })

  it('reads once for many rows while one of them keeps the copy current', async () => {
    vi.mocked(api.GET).mockResolvedValue({ data: [profile('only')] } as never)
    const scope = effectScope()
    scope.run(() => useAuthProfileSelector())
    await vi.runAllTimersAsync()
    scope.run(() => [useAuthProfileSelector(), useAuthProfileSelector()])
    await vi.runAllTimersAsync()

    expect(reads()).toBe(1)
    scope.stop()
    expect(handlers.get('auth_profile.changed')?.size).toBe(0)
  })
})
