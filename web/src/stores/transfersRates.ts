import { ref } from 'vue'

import type { DownloadRates, QueueOverview } from '@/api/types'
import type { UsenetServerLoad } from '@/utils/usenetConnections'

/** Why a queued file waits for an account of its hoster (RD-1540-01). */
export interface AccountWait {
  host: string
  until: string
}

/** What slows a running file down, where the service measured it (RD-1710-02). */
export type SlowReason = 'hoster' | 'drive'

type RatesPayload = Omit<DownloadRates, 'overview'> & { overview?: QueueOverview, paused_for_reconnect?: string[], limit_bytes_per_second?: number | null }

/** What the service measures of the running and waiting files, read once a second. */
export function useTransferRates() {
  const downloadRates = ref<Record<string, number>>({})
  /** Seconds left per file, as the server measured them. Absent means "nothing to say". */
  const downloadEtas = ref<Record<string, number>>({})
  /** Queued files the service holds back for a connection to their host, with that host (RD-1130-02). */
  const downloadHostWaits = ref<Record<string, string>>({})
  /** Queued files every account of their hoster is held for, with the hoster and when one is free (RD-1540-01). */
  const downloadAccountWaits = ref<Record<string, AccountWait>>({})
  /** NNTP connections working for each running Usenet file, and each server's busy ones (RD-1270-21). */
  const downloadConnections = ref<Record<string, number>>({})
  const usenetServers = ref<UsenetServerLoad[]>([])
  /** Running files that became slow, with the reason. */
  const downloadSlowReasons = ref<Record<string, SlowReason>>({})
  /** Files a running reconnect has paused and resumes itself (RD-1640-08). */
  const reconnectPaused = ref<string[]>([])
  const globalRate = ref(0)
  /** The limit on all downloads together in force right now, by hand or by profile; `null` without one. */
  const rateLimit = ref<number | null>(null)
  /** Seconds until the queue is through at the current rate; `null` when no honest figure exists. */
  const queueEta = ref<number | null>(null)
  /** The queue by package with the bytes wanted, as the last reading counted it. */
  const queueOverview = ref<QueueOverview | null>(null)

  /**
   * Takes the rates the server measured. A refusal or a shape we do not recognise leaves the
   * last known figures standing rather than blanking the display for one bad read.
   */
  function applyRates(payload: RatesPayload | undefined): void {
    if (!payload || typeof payload !== 'object' || !Array.isArray(payload.downloads)) return
    const rates: Record<string, number> = {}
    const etas: Record<string, number> = {}
    const connections: Record<string, number> = {}
    const slow: Record<string, SlowReason> = {}
    for (const entry of payload.downloads) {
      rates[entry.id] = entry.bytes_per_second
      if (entry.eta_seconds !== null && entry.eta_seconds !== undefined) etas[entry.id] = entry.eta_seconds
      if (entry.connections) connections[entry.id] = entry.connections
      if (entry.slow_reason) slow[entry.id] = entry.slow_reason
    }
    const hostWaits: Record<string, string> = {}
    for (const wait of payload.waiting_for_host ?? []) hostWaits[wait.id] = wait.host
    const accountWaits: Record<string, AccountWait> = {}
    for (const wait of payload.waiting_for_accounts ?? []) accountWaits[wait.id] = { host: wait.host, until: wait.until }
    downloadRates.value = rates
    downloadEtas.value = etas
    downloadHostWaits.value = hostWaits
    downloadAccountWaits.value = accountWaits
    downloadConnections.value = connections
    downloadSlowReasons.value = slow
    reconnectPaused.value = payload.paused_for_reconnect ?? []
    usenetServers.value = payload.usenet_servers ?? []
    globalRate.value = payload.bytes_per_second ?? 0
    rateLimit.value = payload.limit_bytes_per_second ?? null
    queueEta.value = payload.eta_seconds ?? null
    if (payload.overview) queueOverview.value = payload.overview
  }

  return {
    downloadRates,
    downloadEtas,
    downloadHostWaits,
    downloadAccountWaits,
    downloadConnections,
    downloadSlowReasons,
    usenetServers,
    reconnectPaused,
    globalRate,
    rateLimit,
    queueEta,
    queueOverview,
    applyRates
  }
}
