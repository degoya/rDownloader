import { defineStore } from 'pinia'
import { getCurrentScope, onScopeDispose, ref, shallowRef } from 'vue'

import { api, responseError } from '@/api/client'
import { clearWhenReconnected } from '@/composables/serviceConnection'
import { debouncedEventRefresh } from '@/composables/useDebouncedEventRefresh'
import { useLatestFetch } from '@/composables/useLatestFetch'
import { useNotifications } from '@/composables/useNotifications'
import { i18n } from '@/i18n'
import type { CollectorPackage, LinkCandidate } from '@/api/types'
import { useNzbImportsStore } from '@/stores/nzbImports'
import { type PickListing, useSitePicksStore } from '@/stores/sitePicks'
import { batchError, inBatches } from '@/utils/bulkBatches'
import { isUsenetTransfer, payloadOf } from '@/utils/eventPayload'

import { useCandidateActions } from './collectorCandidates'
import { checkSpacing } from './collectorCheckSpacing'
import { useDeleteActions } from './collectorDeletes'
import { useLinkFilterActions } from './collectorLinkFilters'
import { useMirrorActions } from './collectorMirrors'
import {
  changeBody,
  type CollectorPackageChange,
  duplicatePackageOf,
  type EnqueueBatchResult,
  type GrabberOrderEntry,
  type IntakeInput,
  type IntakeOutcome
} from './collectorShared'

// The store is split over `collectorShared`, `collectorCandidates`, `collectorMirrors`
// (RD-140-27) and `collectorDeletes` (RD-1280-08); these stay importable from here, where callers look for them.
export type { CollectorPackageChange, EnqueueBatchResult, GrabberOrderEntry, IntakeInput, IntakeOutcome } from './collectorShared'

/** Stored server-side as the batch origin; deliberately not translated. */
const WEB_UI_SOURCE_LABEL = 'Web UI'
/**
 * What a paste answers when all it found was a series page whose releases wait for a choice
 * (RD-1170-03): not a failure, the pick board holds the list.
 */
const PICK_WAITING = 'site_rules.pick_waiting'
/**
 * In a hidden tab and while the LinkGrabber is not on screen, the events read the lists at most
 * once per this span (RD-1560-24): the layout needs the package count alone.
 */
export const RELAXED_SPACING_MS = 5_000

export const useCollectorStore = defineStore('collector', () => {
  // Shallow (RD-1560-24): every write replaces a list whole, and thousands of rows made deep
  // proxies of every field for nothing.
  const packages = shallowRef<CollectorPackage[]>([])
  const candidates = shallowRef<LinkCandidate[]>([])
  const pending = ref(false)
  /**
   * The refresh's own flags and the ticket that lets only the newest answer land: `fetching`
   * while one is awaiting the network (the enqueue flag above covers actions only), `settled`
   * once the first has, so a view can tell "still asking" from "nothing collected" (RD-104-07).
   */
  const { fetching, loading, run } = useLatestFetch()
  const error = ref<string | null>(null)
  /**
   * The queue package an enqueue was refused for: the NZB is already in the download list
   * (`409 nzb.already_enqueued`), and the alert offers the way to it (RD-1590-14).
   */
  const queuedDuplicate = ref<string | null>(null)
  // A "service could not be reached" alert ends with the outage.
  clearWhenReconnected(error)
  const enqueuingIds = ref<Set<string>>(new Set())
  /** Links a capture had to leave out, until the LinkGrabber showed it once (RD-1650-21). */
  const capturedLeftOut = ref(0)
  const deletingIds = ref<Set<string>>(new Set())
  /** When the last read started, for the spacing of the reads. */
  let lastRead = 0
  /** While links are being checked, the reads of a long list are spaced too (RD-1630-01). */
  const checks = checkSpacing(RELAXED_SPACING_MS)
  /** How many LinkGrabber views are mounted (`followClosely`). */
  let closeFollowers = 0

  async function refresh(): Promise<void> {
    const nzb = useNzbImportsStore()
    lastRead = Date.now()
    // A rejection answers `null` here rather than reaching the caller, so only the newest read
    // reports it; `run` brings `fetching` down either way, or the event debounce would re-arm
    // behind it for good and the LinkGrabber would stop following events until a reload.
    await run(
      () => Promise.all([
        api.GET('/api/v1/collector/packages'),
        api.GET('/api/v1/collector/candidates'),
        nzb.refresh()
      ]).catch(() => null),
      (answer) => {
        if (!answer) return void (error.value = responseError(undefined))
        const [packageResponse, candidateResponse] = answer
        if (packageResponse.data && candidateResponse.data) {
          packages.value = packageResponse.data
          candidates.value = candidateResponse.data
          checks.listed(candidateResponse.data)
          error.value = null
        } else {
          error.value = responseError(packageResponse.data ? candidateResponse : packageResponse)
        }
      }
    )
  }

  const { renameCandidate, setMediaVariant, fetchMediaFormats, previewMediaSelection, previewMediaOutput, setAuthProfile, setMediaSelection, replayPreview, grantReplayConsent, revokeReplayConsent } =
    useCandidateActions({ candidates, error, refresh })
  const { mirrorPreference, loadMirrorPreference, setMirrorPreference, chooseMirror, dissolveMirror } =
    useMirrorActions({ error, refresh })
  const { applyLinkFilters, unhideCandidates } = useLinkFilterActions({ error, refresh })

  const notifications = useNotifications()

  /**
   * Raises the desktop notification for freshly arrived links.
   *
   * The server emits `collector.intake` for every intake path (web UI, browser extension,
   * hotfolder, subscriptions), so this covers all of them. While a capture agent is connected it
   * shows the toast on the desktop, and the service says so on the event (`agent_toast`): one
   * surface per intake, so the tab stays quiet then (RD-1260-04). A hand-over the browser
   * extension announces itself carries `extension_notice`, and the tab stays quiet for it too
   * (RD-1270-05).
   */
  function announceIntake(event: MessageEvent<string>): void {
    let payload: { candidate_count?: number, package_count?: number, agent_toast?: boolean, extension_notice?: boolean }
    try {
      payload = (JSON.parse(event.data) as { payload?: typeof payload }).payload ?? {}
    } catch {
      return
    }
    if (payload.agent_toast === true || payload.extension_notice === true) return
    const links = payload.candidate_count ?? 0
    if (links <= 0) return
    notifications.notify(
      i18n.global.t('linkgrabber.notifications.intake_title'),
      i18n.global.t('linkgrabber.notifications.intake_body', { count: links }, links),
      { tag: 'intake' }
    )
  }

  async function collect(input: IntakeInput): Promise<IntakeOutcome> {
    pending.value = true
    const response = await api.POST('/api/v1/collector/batches', {
      body: {
        source: 'manual',
        source_label: WEB_UI_SOURCE_LABEL,
        text: input.text,
        ...(input.packageName ? { package_name: input.packageName } : {}),
        ...(input.password ? { password: input.password } : {})
      }
    })
    pending.value = false
    if (!response.data) {
      const failure = response.error as { code?: string, params?: Record<string, string> } | undefined
      if (failure?.code === PICK_WAITING) {
        error.value = null
        void useSitePicksStore().listed()
        const listed = Number(failure.params?.entries ?? 0)
        return { ok: true, skippedExcluded: 0, skippedDisabled: 0, crawledFound: 0, crawledDropped: 0, crawledLeftOut: 0, listed }
      }
      error.value = responseError(response)
      return { ok: false, skippedExcluded: 0, skippedDisabled: 0, crawledFound: 0, crawledDropped: 0, crawledLeftOut: 0 }
    }
    error.value = null
    const skippedExcluded = response.data.skipped_excluded
    const skippedDisabled = response.data.skipped_disabled
    const crawledFound = response.data.crawled_found
    const crawledDropped = response.data.crawled_dropped
    await refresh()
    return { ok: true, skippedExcluded, skippedDisabled, crawledFound, crawledDropped, crawledLeftOut: response.data.crawled_left_out }
  }

  async function updatePackages(ids: string[], change: CollectorPackageChange): Promise<boolean> {
    if (!ids.length) return false
    if (ids.length === 1 && ids[0]) {
      const response = await api.PATCH('/api/v1/collector/packages/{id}', { params: { path: { id: ids[0] } }, body: changeBody(change) })
      if (!response.data) {
        error.value = responseError(response)
        return false
      }
      error.value = null
      await refresh()
      return true
    }
    // The bulk routes take at most 500 ids; a larger selection goes in batches.
    const run = await inBatches(ids, batch => api.POST('/api/v1/collector/packages/bulk', { body: { ids: batch, ...changeBody(change) } }))
    if (run.data.length) await refresh()
    error.value = batchError(run)
    return !run.failure
  }

  /**
   * Stores the manual order of the whole LinkGrabber list — collector packages and NZB imports
   * in one sequence, which is what lets an NZB row be dragged at all.
   *
   * `after` is the row the listed ones are placed behind, `null` the head of the list. Naming it
   * is what keeps the request the size of the move instead of the size of the list.
   */
  async function reorderEntries(entries: GrabberOrderEntry[], after: GrabberOrderEntry | null = null): Promise<boolean> {
    const response = await api.POST('/api/v1/collector/entries/reorder', { body: { entries, after } })
    if (!response.data) error.value = responseError(response)
    await refresh()
    return Boolean(response.data)
  }

  async function reorderCandidates(packageId: string, ids: string[]): Promise<boolean> {
    const response = await api.POST('/api/v1/collector/candidates/reorder', { body: { package_id: packageId, ids } })
    if (!response.data) error.value = responseError(response)
    return Boolean(response.data)
  }

  /**
   * Moves links into a package. In batches, only the first one may create a new package: the
   * ones after it go into the package that batch created, not into a namesake of their own.
   */
  async function moveCandidates(ids: string[], target: { packageId?: string, newPackageName?: string }): Promise<boolean> {
    let packageId = target.packageId
    const run = await inBatches(ids, async batch => {
      const response = await api.POST('/api/v1/collector/candidates/move', {
        body: { ids: batch, ...(packageId ? { package_id: packageId } : {}), ...(!packageId && target.newPackageName ? { new_package_name: target.newPackageName } : {}) }
      })
      packageId ??= response.data?.id
      return response
    })
    await refresh()
    // After the refresh, which clears `error` when the lists load.
    if (run.failure) error.value = batchError(run)
    return !run.failure
  }

  async function checkLinks(ids?: string[]): Promise<boolean> {
    // Without ids the service checks everything; named ids are a bulk request and go in batches
    // of what one request may carry (RD-1560-09).
    if (!ids?.length) {
      const response = await api.POST('/api/v1/collector/candidates/check', { body: { ids: ids ?? null } })
      if (!response.data) error.value = responseError(response)
      return Boolean(response.data)
    }
    const run = await inBatches(ids, batch => api.POST('/api/v1/collector/candidates/check', { body: { ids: batch } }))
    if (run.failure) error.value = batchError(run)
    return !run.failure
  }

  async function regroup(): Promise<boolean> {
    const response = await api.POST('/api/v1/collector/packages/regroup')
    if (!response.data) error.value = responseError(response)
    await refresh()
    return Boolean(response.data)
  }

  /**
   * Hands packages to the queue. `candidateIds` narrows it to those of their links — what the
   * LinkGrabber shows while a filter hides the rest, which then stay behind in their package.
   */
  async function enqueuePackages(ids: string[], paused = false, candidateIds?: string[]): Promise<EnqueueBatchResult> {
    const empty: EnqueueBatchResult = { created: 0, links: 0, failed: 0, firstError: null, freeDownloadFiles: 0 }
    if (!ids.length) return empty
    pending.value = true
    enqueuingIds.value = new Set(ids)
    // Read before the request: a refused batch refreshes the list, and the links that did go
    // are counted from what was there when they were sent.
    const before = candidates.value
    const run = await inBatches(ids, batch => api.POST('/api/v1/collector/packages/enqueue', {
      body: { ids: batch, paused, ...(candidateIds ? { candidate_ids: candidateIds } : {}) }
    }))
    enqueuingIds.value = new Set()
    pending.value = false
    queuedDuplicate.value = null
    if (run.failure) {
      await refresh()
      error.value = batchError(run)
      queuedDuplicate.value = duplicatePackageOf(run.failure)
      if (!run.data.length) return empty
    } else {
      error.value = null
    }
    // Drop the enqueued packages locally instead of waiting for a round trip: the caller
    // refreshes both lists straight afterwards, so re-reading here only delayed the rows
    // disappearing by the length of three more GETs.
    // Only what was sent goes: a package that kept links the filter hid keeps its row.
    const enqueued = new Set(run.data.flatMap((result, index) => result.created.length ? run.sent[index] ?? [] : []))
    const sent = candidateIds ? new Set(candidateIds) : null
    const went = (item: LinkCandidate): boolean => Boolean(item.package_id && enqueued.has(item.package_id) && (sent === null || sent.has(item.id)))
    if (enqueued.size) {
      candidates.value = candidates.value.filter(item => !went(item))
      const kept = new Set(candidates.value.map(item => item.package_id))
      packages.value = packages.value.filter(item => !enqueued.has(item.id) || kept.has(item.id))
    }
    return {
      created: run.data.reduce((sum, result) => sum + result.created.length, 0),
      links: enqueued.size ? before.filter(went).length : 0,
      failed: run.data.reduce((sum, result) => sum + result.failed, 0),
      firstError: run.data.find(result => result.first_error)?.first_error ?? null,
      freeDownloadFiles: run.data.reduce((sum, result) => sum + result.free_download_files, 0)
    }
  }

  async function enqueueCandidate(id: string): Promise<boolean> {
    if (enqueuingIds.value.has(id)) return false
    enqueuingIds.value = new Set([...enqueuingIds.value, id])
    const response = await api.POST('/api/v1/collector/candidates/{id}/enqueue', { params: { path: { id } } })
    const next = new Set(enqueuingIds.value)
    next.delete(id)
    enqueuingIds.value = next
    if (!response.data) {
      error.value = responseError(response)
      return false
    }
    await refresh()
    return true
  }

  const { deleteCandidate, deleteCandidates, deletePackage, clearCandidates } =
    useDeleteActions({ candidates, deletingIds, pending, error, refresh })

  /**
   * The LinkGrabber changed. One kind of change is news of its own (RD-1190-17): a page whose
   * releases wait for a choice, listed by whichever intake — a copied link, the browser
   * extension, Click'n'Load — goes to the pick board, which opens its drawer.
   */
  function collectorChanged(event: MessageEvent<string>): void {
    events.schedule()
    let payload: { candidate_id?: string, pick_listed?: PickListing, links_left_out?: number }
    try {
      payload = (JSON.parse(event.data) as { payload?: typeof payload }).payload ?? {}
    } catch {
      return
    }
    if (payload.candidate_id) checks.settled(payload.candidate_id)
    if (payload.pick_listed?.list) void useSitePicksStore().announced(payload.pick_listed)
    if (payload.links_left_out) capturedLeftOut.value += payload.links_left_out
  }

  /** Imports and their jobs are listed here; a running transfer's checkpoints change none of them. */
  function usenetChanged(event: MessageEvent<string>): void {
    if (!isUsenetTransfer(payloadOf(event))) events.schedule()
  }

  /**
   * Whether an event's read still waits: for the relaxed spacing in a hidden tab or with no
   * LinkGrabber shown, else for the one a running check asks for.
   */
  function spaced(): boolean {
    const relaxed = closeFollowers === 0 || document.visibilityState === 'hidden'
    return Date.now() - lastRead < (relaxed ? RELAXED_SPACING_MS : checks.spacingMs())
  }

  /**
   * From the LinkGrabber view's setup: while it is mounted and the tab is shown, an event reads the
   * lists at once, but for a long list being checked. A read owed from before is made as soon as the view is there.
   */
  function followClosely(): void {
    if (!getCurrentScope()) return
    closeFollowers += 1
    onScopeDispose(() => { closeFollowers -= 1 })
  }

  const events = debouncedEventRefresh(
    ['category.changed'],
    refresh,
    {
      // Re-armed while busy, so an owed read waits for the spacing rather than being dropped.
      busy: () => fetching.value || spaced(),
      // Links arriving from anywhere (web UI, extension, hotfolder, subscriptions) announce
      // themselves here; the desktop toast is raised from the same envelope.
      handlers: { 'collector.intake': announceIntake, 'collector.changed': collectorChanged, 'usenet.changed': usenetChanged }
    }
  )

  /** The NZB imports follow their remote jobs too, for the hand-over badge (RD-191-13). */
  function connectEvents(): void {
    events.connect()
    useNzbImportsStore().connectEvents()
  }

  function disconnectEvents(): void {
    events.disconnect()
    useNzbImportsStore().disconnectEvents()
  }

  /*
   * `loading` is the collector's own fetch as a view has to show it: the **first** one has not
   * settled yet. Not `fetching || !settled` (RD-106-19): collector refreshes are driven by event
   * bursts, and on an empty list the empty state traded places with the skeleton on each round
   * trip. A first fetch that failed settles too, so `DataState` shows its error; `fetching`
   * stays the per-refresh flag, as `pending` stays the enqueue flag the buttons bind.
   */
  return {
    packages,
    candidates,
    pending,
    loading,
    error,
    queuedDuplicate,
    enqueuingIds,
    deletingIds,
    capturedLeftOut,
    refresh,
    collect,
    updatePackages,
    reorderEntries,
    reorderCandidates,
    moveCandidates,
    renameCandidate,
    setMediaVariant,
    fetchMediaFormats,
    previewMediaSelection,
    previewMediaOutput,
    setAuthProfile,
    setMediaSelection,
    checkLinks,
    regroup,
    mirrorPreference,
    loadMirrorPreference,
    setMirrorPreference,
    chooseMirror,
    dissolveMirror,
    applyLinkFilters,
    unhideCandidates,
    enqueuePackages,
    enqueueCandidate,
    replayPreview,
    grantReplayConsent,
    revokeReplayConsent,
    deleteCandidate,
    deleteCandidates,
    deletePackage,
    clearCandidates,
    connectEvents,
    disconnectEvents,
    followClosely
  }
})
