/** Renewing the cookie of a sign-in that stays (RD-1750-05). */
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { defineComponent, h } from 'vue'
import { apiClientMock } from '@/test/mocks'

import { useSessionStore } from '@/stores/session'
import { mountComponent, settle } from '@/test/mount'

const post = vi.hoisted(() => vi.fn())
vi.mock('@/api/client', () => apiClientMock({ POST: post }))

const { useSessionRenewal } = await import('./useSessionRenewal')
const HOUR = 60 * 60 * 1000

function open(stays: boolean) {
  const session = useSessionStore()
  session.initialized = true
  session.authenticated = true
  session.staysSignedIn = stays
  return { session, view: mountComponent(defineComponent({ setup: () => { useSessionRenewal(); return () => h('p') } }), { keepPinia: true }) }
}

describe('useSessionRenewal', () => {
  beforeEach(() => {
    vi.useFakeTimers()
    setActivePinia(createPinia())
    post.mockReset().mockResolvedValue({ data: { stays_signed_in: true, renewed: false } })
  })
  afterEach(() => vi.useRealTimers())

  it('asks at once and every hour, and stops with the page', async () => {
    const { view } = open(true)
    await settle()
    expect(post).toHaveBeenCalledTimes(1)
    expect(post.mock.calls[0]?.[0]).toBe('/api/v1/auth/session/renew')
    await vi.advanceTimersByTimeAsync(2 * HOUR)
    expect(post).toHaveBeenCalledTimes(3)
    view.unmount()
    await vi.advanceTimersByTimeAsync(2 * HOUR)
    expect(post).toHaveBeenCalledTimes(3)
  })

  it('uses a new cookie at once, so that the old one is retired', async () => {
    post.mockResolvedValueOnce({ data: { stays_signed_in: true, renewed: true } })
    open(true)
    await settle()
    expect(post).toHaveBeenCalledTimes(2)
  })

  it('never asks for an ordinary session, and stops once the choice was switched off', async () => {
    const ordinary = open(false)
    await vi.advanceTimersByTimeAsync(HOUR)
    expect(post).not.toHaveBeenCalled()
    ordinary.view.unmount()

    post.mockResolvedValue({ data: { stays_signed_in: false, renewed: false } })
    const { session } = open(true)
    await settle()
    expect(session.staysSignedIn).toBe(false)
    await vi.advanceTimersByTimeAsync(2 * HOUR)
    expect(post).toHaveBeenCalledTimes(1)
  })

  it('goes on after a call that failed', async () => {
    post.mockRejectedValueOnce(new DOMException('late', 'TimeoutError'))
    open(true)
    await vi.advanceTimersByTimeAsync(HOUR)
    expect(post).toHaveBeenCalledTimes(2)
  })
})
