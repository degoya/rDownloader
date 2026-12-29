/**
 * Asks the service for a new cookie while the sign-in is one that stays (RD-1750-05): when the
 * interface opens, every hour, and when a tab comes back that slept through the hour. The service
 * decides whether one is due; an ordinary session is never asked for, or an open tab would keep it.
 */
import { onBeforeUnmount, watch } from 'vue'

import { api } from '@/api/client'
import { useSessionStore } from '@/stores/session'

const EVERY_MS = 60 * 60 * 1000
/** An answer later than this could overwrite a cookie another tab got in the meantime. */
const GIVE_UP_MS = 20_000

async function ask(): Promise<{ stays_signed_in: boolean, renewed: boolean } | undefined> {
  try {
    const response = await api.POST('/api/v1/auth/session/renew', { signal: AbortSignal.timeout(GIVE_UP_MS) })
    return response.data
  } catch {
    // Given up or offline: the cookie at hand still holds, and the next hour asks again.
    return undefined
  }
}

/** One tab at a time where the browser can arrange that; it offers locks on secure pages only. */
async function alone(work: () => Promise<void>): Promise<void> {
  if (!('locks' in navigator)) return work()
  await navigator.locks.request('rd-session-renewal', { ifAvailable: true }, lock => lock ? work() : undefined)
}

export function useSessionRenewal(): void {
  const session = useSessionStore()
  let timer: ReturnType<typeof setInterval> | undefined
  let asked = 0

  async function renew(): Promise<void> {
    asked = Date.now()
    await alone(async () => {
      const answer = await ask()
      if (answer && !answer.stays_signed_in) session.staysSignedIn = false
      // The first use of the new cookie puts it in force and retires the old one.
      if (answer?.renewed) await ask()
    })
  }

  function shownAgain(): void {
    if (document.visibilityState === 'visible' && Date.now() - asked >= EVERY_MS) void renew()
  }

  function stop(): void {
    clearInterval(timer)
    timer = undefined
    document.removeEventListener('visibilitychange', shownAgain)
  }

  watch(() => session.ready && session.staysSignedIn, (staying) => {
    stop()
    if (!staying) return
    void renew()
    timer = setInterval(() => void renew(), EVERY_MS)
    document.addEventListener('visibilitychange', shownAgain)
  }, { immediate: true })
  onBeforeUnmount(stop)
}
