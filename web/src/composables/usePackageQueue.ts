import { useLocalStorage } from '@vueuse/core'
import { computed } from 'vue'

import type { Category, Download, DownloadPackage } from '@/api/types'
import { effectiveWindow } from '@/composables/usePackageDownloadWindow'
import type { QueueGroup } from '@/composables/useQueueSelection'
import { useQueuePauseStore } from '@/stores/queuePause'
import { useTransfersStore } from '@/stores/transfers'
import { windowOpen } from '@/utils/downloadWindow'

/** Why a package's waiting files do not stand in line right now. */
export type PackageHold = 'paused' | 'queue_paused' | 'start_after' | 'window' | 'schedule' | 'accounts' | 'retry'

/**
 * What a package is to the queue at this moment (RD-1730-06): at work, waiting at a place, or
 * held for a known reason. `loading` fetches; `working` only checks, repairs or unpacks its files.
 */
export type PackageQueueState =
  | { kind: 'loading' | 'working' }
  | { kind: 'waiting', place: number, waiting: number }
  | { kind: 'held', reason: PackageHold, until: string | null, host?: string }

interface PackageQueueInput {
  /** Every package in the service's order: priority first, then position. */
  packages: readonly DownloadPackage[]
  /** Every file, whatever the view's filter hides. */
  downloads: readonly Download[]
  categories: Category[]
  /** Queued files whose hoster's accounts are all at their limit (RD-1540-01). */
  accountWaits: Record<string, { host: string, until: string }>
  /** The queue's own pause is in force. */
  queuePaused: boolean
  /** A bandwidth profile pauses downloads. */
  schedulePaused: boolean
  timezone: string
  now: number
}

/** Whether the package fetches or works on a file: what the row marks and "Active first" lifts. */
function isPackageActive(state: PackageQueueState | undefined): boolean {
  return state?.kind === 'loading' || state?.kind === 'working'
}

const LOADING: readonly string[] = ['resolving', 'downloading']
const WORKING: readonly string[] = ['verifying', 'repairing', 'extracting']

function earliest(times: readonly string[]): string | null {
  return times.reduce<string | null>((first, time) =>
    first === null || Date.parse(time) < Date.parse(first) ? time : first, null)
}

/** The state of one package without its place; `null` when there is nothing to say about it. */
function stateOf(pkg: DownloadPackage, files: readonly Download[], input: PackageQueueInput): PackageQueueState | 'waiting' | null {
  if (files.some(file => LOADING.includes(file.state))) return { kind: 'loading' }
  if (files.some(file => WORKING.includes(file.state))) return { kind: 'working' }
  const waiting = files.filter(file => file.state === 'queued' || file.state === 'retry_wait')
  if (!waiting.length) {
    // A failure says itself with its count; a pause had no word on the package at all.
    return files.some(file => file.state === 'paused') ? { kind: 'held', reason: 'paused', until: null } : null
  }
  if (input.queuePaused) return { kind: 'held', reason: 'queue_paused', until: null }
  if (pkg.start_after && Date.parse(pkg.start_after) > input.now) {
    return { kind: 'held', reason: 'start_after', until: pkg.start_after }
  }
  const window = effectiveWindow(pkg, input.categories)
  if (window && !windowOpen(window, input.timezone, new Date(input.now))) return { kind: 'held', reason: 'window', until: null }
  if (input.schedulePaused && !window?.ignore_schedule_pause) return { kind: 'held', reason: 'schedule', until: null }
  const retries: string[] = []
  const accounts: { host: string, until: string }[] = []
  for (const file of waiting) {
    const account = file.state === 'queued' ? input.accountWaits[file.id] : undefined
    if (account) accounts.push(account)
    else if (file.state === 'retry_wait' && file.next_retry_at && Date.parse(file.next_retry_at) > input.now) retries.push(file.next_retry_at)
    // One file that may start is enough to stand in line.
    else return 'waiting'
  }
  const until = earliest(accounts.map(account => account.until))
  const account = accounts.find(entry => entry.until === until)
  return account
    ? { kind: 'held', reason: 'accounts', until, host: account.host }
    : { kind: 'held', reason: 'retry', until: earliest(retries) }
}

/**
 * Every package's state by id. The place counts the waiting packages in the order the service
 * offers its free places in (`PACKAGE_ORDER` in `rd-db`, read by the dispatch pass and by the
 * package list alike). A held package has no place and takes none: the pass skips it.
 */
export function packageQueueStates(input: PackageQueueInput): Record<string, PackageQueueState> {
  const files = new Map<string, Download[]>()
  for (const download of input.downloads) {
    const bucket = files.get(download.package_id)
    if (bucket) bucket.push(download)
    else files.set(download.package_id, [download])
  }
  const states: Record<string, PackageQueueState> = {}
  const line: string[] = []
  for (const pkg of input.packages) {
    const state = stateOf(pkg, files.get(pkg.id) ?? [], input)
    if (state === 'waiting') line.push(pkg.id)
    else if (state) states[pkg.id] = state
  }
  line.forEach((id, index) => { states[id] = { kind: 'waiting', place: index + 1, waiting: line.length } })
  return states
}

/** How often the states are worked out again without an event, for a start time or a window that came. */
const CLOCK_MS = 10_000

/**
 * The download list's packages as the queue sees them, and "Active first" (RD-1730-06): packages
 * at work on top, each part in the order it had. That is the view's alone, off by default and
 * remembered per browser; the queue, its places and what a drag writes keep the real order.
 */
export function usePackageQueue(categories: () => Category[]) {
  const transfers = useTransfersStore()
  const queuePause = useQueuePauseStore()
  const activeFirst = useLocalStorage('rdownloader-active-first-downloads', false)
  // Its own value, so the store's clock, which ticks every second, does not run through the list.
  const tick = computed(() => Math.floor(queuePause.now / CLOCK_MS))

  const states = computed(() => {
    void tick.value
    return packageQueueStates({
      packages: transfers.packages,
      downloads: transfers.downloads,
      categories: categories(),
      accountWaits: transfers.downloadAccountWaits,
      queuePaused: queuePause.active,
      schedulePaused: queuePause.schedulePause !== null,
      timezone: queuePause.scheduleTimezone,
      now: Date.now()
    })
  })

  function arrange(groups: QueueGroup[]): QueueGroup[] {
    if (!activeFirst.value) return groups
    const active = (group: QueueGroup) => isPackageActive(states.value[group.package.id])
    return [...groups.filter(active), ...groups.filter(group => !active(group))]
  }

  return { states, activeFirst, arrange }
}
