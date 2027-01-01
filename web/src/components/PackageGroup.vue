<script setup lang="ts">
import { computed, inject, ref } from 'vue'
import { useI18n } from 'vue-i18n'

import type { Category, Download, DownloadPackage, DownloadPriority, PostprocessStep } from '@/api/types'
import DragHandle from '@/components/DragHandle.vue'
import EnrichmentChips from '@/components/EnrichmentChips.vue'
import NzbFileList from '@/components/NzbFileList.vue'
import PackageQueueLine from '@/components/PackageQueueLine.vue'
import PostprocessSteps from '@/components/PostprocessSteps.vue'
import SearchableSelect from '@/components/SearchableSelect.vue'
import type { NzbHandOverTarget } from '@/composables/useNzbHandOver'
import { usePackageCounts } from '@/composables/usePackageCounts'
import { usePackageDownloadWindow } from '@/composables/usePackageDownloadWindow'
import type { PackageQueueState } from '@/composables/usePackageQueue'
import { usePackageStartAfter } from '@/composables/usePackageStartAfter'
import { useRowLabel } from '@/composables/useRowLabel'
import { useStopMark } from '@/composables/useStopMark'
import { formatByteProgress, formatDuration, formatMoment, formatPercent, formatRate, hasExtractable, postprocessStageLabel, priorityItems } from '@/utils/format'
import { pickableCategories } from '@/utils/pickableCategories'
import { NO_SELECTION } from '@/utils/select'
import { sourcePageUrl } from '@/utils/sourcePage'
import { type PackageConnections, packageConnectionsTitle } from '@/utils/usenetConnections'

const PRIORITY_ITEMS = computed(() => priorityItems())
const { t } = useI18n()
const rowLabel = useRowLabel()

/**
 * The header row of one package.
 *
 * Until RD-106-12 this component also rendered the package's files. It does not any more: the
 * queue flattens itself into one stream of rows — header, then the files while the package is
 * open — so that the list can be virtualized, and a row that owns its children cannot be part
 * of such a stream. `open` therefore arrives as a prop and the toggle is reported upwards.
 */
const props = defineProps<{
  package: DownloadPackage
  /** The package's files as the active filter shows them; read for the counters and the totals. */
  downloads: Download[]
  categories: Category[]
  selection: 'none' | 'some' | 'all'
  /** Whether the view is currently rendering this package's file rows below the header. */
  open: boolean
  /** Every file of the package is finished (store getter, unaffected by the view filter). */
  complete: boolean
  /** Combined live rate of all files in the package, in bytes per second. */
  packageRate: number
  /** Seconds left for the whole package, or `null` when no figure can be measured. */
  packageEta: number | null
  dragging: boolean
  canPause: boolean
  canResume: boolean
  controlBusy: 'pause' | 'resume' | null
  /** The view's "Show metadata" switch is off: the enricher chips stay stored, only unshown (RD-150-19). */
  hideMetadata?: boolean
  /**
   * Accounts the NZB behind this package can be handed to (RD-191-13); empty while the
   * Downloads switch is off or no account takes NZB files.
   */
  remoteTargets?: NzbHandOverTarget[]
  /** The provider the package's NZB was handed to, or `null`. */
  handedOverTo?: string | null
  /** The NNTP connections its files hold right now (RD-1270-21); `null` while none. */
  connections?: PackageConnections | null
  /** At work, waiting at a place or held (RD-1730-06); absent when there is nothing to say. */
  queueState?: PackageQueueState | undefined
}>()
const emit = defineEmits<{
  select: [id: string, selected: boolean]
  category: [id: string, categoryId: string | null]
  priority: [id: string, priority: DownloadPriority]
  rename: [id: string]
  /** The collision policy and the files' duplicates (RD-150-01). */
  storage: [id: string]
  extract: [id: string]
  forceExtract: [id: string]
  dragstart: [id: string]
  drop: [id: string]
  /** Keyboard alternative to the drag: -1 moves the package up, 1 moves it down. */
  move: [id: string, delta: -1 | 1]
  /** The chevron was used; the view decides whether the file rows are in the stream. */
  toggle: [id: string]
  /** Every package the view shows, open or closed at once (RD-1170-01). */
  openAll: []
  closeAll: []
  deletePackage: [id: string]
  copyPath: [path: string]
  /** Every file's address of the package onto the clipboard; the view gathers them (RD-190-21). */
  copyLinks: [id: string]
  pausePackage: [id: string]
  resumePackage: [id: string]
  /** The NZB behind the package to that account's provider (RD-191-13). */
  handOver: [id: string, accountId: string]
  /** Every failed and blocked file of the package back to the queue (RD-1190-15). */
  resetFailed: [id: string]
  /** The failed package reset whole: every file deleted, downloaded again from the start (RD-1390-07). */
  resetPackage: [id: string]
  /** The package as a link file; resolved again with the plugin installed now (RD-1210-01). */
  export: [id: string]
  reresolve: [id: string]
}>()
/** What the handle announces: the drag, and the keys that do the same without a mouse. */
const dragTitle = computed(() => `${t('downloads.package.drag_title')} — ${t('common.a11y.reorder_keys')}`)

const hasArchive = computed(() => hasExtractable(props.downloads))
/**
 * The page the package came from, offered only when its files name exactly one: a playlist's
 * files each have a page of their own, and picking one of them would open the wrong one.
 */
const sourcePage = computed(() => {
  const pages = new Set(props.downloads.map(item => sourcePageUrl(item.media?.page_url)).filter(page => page !== null))
  return pages.size === 1 ? [...pages][0] ?? null : null
})
/**
 * Fields enrichers contributed to the links this package was built from (RD-107-02).
 *
 * The same chips the LinkGrabber row shows, with the same tooltip naming the plugin and the
 * time it answered: a value the application did not resolve itself has to stay recognisable
 * as somebody else's answer. Until now they lived on the candidate alone, so an auto-queueing
 * subscription showed them for the few seconds before the link moved on.
 */
const enrichment = computed(() => props.package.enrichment ?? [])
/** Empty whenever the estimate would be invented; the row then simply shows the rate. */
const etaLabel = computed(() => formatDuration(props.packageEta))
const showSteps = ref(false)
const showSegments = ref(false)
const usenet = computed(() => props.package.kind === 'usenet')
const steps = ref<PostprocessStep[]>([])
const stepsLoading = ref(false)
const loadSteps = inject<(id: string) => Promise<PostprocessStep[]>>('loadPostprocess', async () => [])

async function toggleSteps(): Promise<void> {
  showSteps.value = !showSteps.value
  if (!showSteps.value) return
  stepsLoading.value = true
  steps.value = await loadSteps(props.package.id)
  stepsLoading.value = false
}
/** The package's counts and download progress, recovery volumes nobody needs left out (`usePackageCounts`). */
const { finished, heldBackCount, wantedCount, activeCount, errorCount, stuckCount, counted, committed, total, downloadProgress, waitingForParts } =
  usePackageCounts(() => props.downloads, () => usenet.value)
/** "1 of 2 files finished", and how many more are held back: mirrors standing by, repair data not needed yet. */
const finishedTitle = computed(() => {
  const title = t('downloads.package.finished_title', { finished: finished.value, total: wantedCount.value })
  return heldBackCount.value ? `${title} · ${t('downloads.package.held_back', { count: heldBackCount.value }, heldBackCount.value)}` : title
})
/**
 * A Usenet package counts its connections instead of its running files (RD-1270-21): two files
 * hold all ten of a server's connections, and "2 active" said nothing of the other eight.
 */
const busyConnections = computed(() => usenet.value ? props.connections ?? null : null)
const connectionsTitle = computed(() => busyConnections.value ? packageConnectionsTitle(busyConnections.value) : '')
/** A package at work carries an edge beside its word and icon, so it stands out in a long list. */
const atWork = computed(() => props.queueState?.kind === 'loading' || props.queueState?.kind === 'working')
const postprocessing = computed(() => props.package.state === 'postprocessing')
const postprocessFailed = computed(() => props.package.state === 'failed')
/** Persisted unpack outcome of the last pipeline run; survives completion. */
const extraction = computed<string | null>(() => props.package.extraction_result ?? null)
/** Everything arrived and no unpack program was there: a warning in place of "finished". */
const notUnpacked = computed(() => props.package.state === 'completed' && extraction.value === 'not_unpacked')
/** While the pipeline runs the header bar follows the stage progress instead of the download aggregate. */
const progress = computed(() => postprocessing.value ? props.package.postprocess?.percent ?? 0 : downloadProgress.value)
const stageBadge = computed(() => {
  if (!postprocessing.value) return ''
  const stage = postprocessStageLabel(props.package.postprocess?.stage)
  const percent = props.package.postprocess?.percent
  return percent === null || percent === undefined ? stage : t('downloads.package.postprocess_progress', { stage, percent })
})
const categoryItems = computed(() => [
  { label: t('downloads.bulk.default_category'), value: NO_SELECTION },
  ...pickableCategories(props.categories, props.package.category_id).map(category => ({ label: category.name, value: category.id }))
])
const categoryModel = computed({
  get: () => props.package.category_id ?? NO_SELECTION,
  set: (value: string) => emit('category', props.package.id, value === NO_SELECTION ? null : value)
})
/**
 * The priority as an arrow rather than a spelled-out select (RD-109-30).
 *
 * Three levels whose order is the whole meaning do not need 96px of text beside a file name
 * that has none left. The glyph is the level; the name of the level stays on the control, and
 * every level stays reachable and named inside the menu.
 */
const PRIORITY_ICONS: Record<DownloadPriority, string> = {
  high: 'i-lucide-arrow-up',
  normal: 'i-lucide-minus',
  low: 'i-lucide-arrow-down'
}
/**
 * Whether the priority was chosen or comes from the category (RD-1590-06): an inherited one
 * follows the package into another category, so the control says where it comes from.
 */
const priorityLabel = computed(() => t(
  props.package.priority_chosen || !props.package.category_id
    ? 'downloads.package.priority_value'
    : 'downloads.package.priority_inherited',
  { priority: t(`common.priority.${props.package.priority}`) }
))
const priorityActions = computed(() => [PRIORITY_ITEMS.value.map(item => ({
  label: item.label,
  icon: PRIORITY_ICONS[item.value],
  onSelect: () => emit('priority', props.package.id, item.value)
}))])
/**
 * The password is worth a row's width exactly while it still opens something (RD-109-30).
 *
 * Once the archives are out, it opens nothing: the 30 characters it took were taken from the
 * name beside it. While the unpack is outstanding or has failed it stays, because that is when
 * somebody needs to read it.
 *
 * Both halves are required, and the second one is not redundant. `extraction_result` is the
 * outcome of the *last* pipeline run and survives completion, so a package that was unpacked
 * once still reports `success` while files added to it afterwards are downloading — and that
 * is precisely when the password is needed again. Hiding it on the unpack alone would take it
 * away mid-download.
 */
const downloadsDone = computed(() =>
  counted.value.length > 0 && counted.value.every(item => item.state === 'completed'))
const showPassword = computed(() =>
  props.package.has_password && !(downloadsDone.value && extraction.value === 'success'))
const failedLabel = computed(() => notUnpacked.value
  ? t('downloads.package.not_unpacked')
  : extraction.value === 'failed' ? t('downloads.package.extract_failed') : t('downloads.package.postprocess_failed'))
/**
 * Everything but the package's own start/stop control, which is the one action that is worth a
 * row's width: it acts on every file at once and it is the one somebody reaches for while the
 * package is running. The rest are deliberate acts that can afford a menu, and they keep the
 * labels they carried as `aria-label`s. The file rows below have worked this way since RD-106-12
 * — one dropdown, no loose icons — so the header now reads like its own children. A right-click
 * on the header opens the same entries (`UContextMenu`, RD-1240-14).
 */
/**
 * The accounts the package's NZB can go to, under a heading of their own (RD-191-13): offered in
 * every state of the package, a failed one above all, whose articles the own servers lacked.
 */
const handOverActions = computed(() => props.package.nzb_import_id && props.remoteTargets?.length
  ? [[
      { type: 'label' as const, label: t('downloads.package.hand_over') },
      ...props.remoteTargets.map(target => ({
        label: target.label,
        icon: 'i-lucide-cloud-upload',
        description: t('downloads.package.hand_over_hint'),
        onSelect: () => emit('handOver', props.package.id, target.accountId)
      }))
    ]]
  : [])
/** The queue's stop mark on the whole package (RD-1210-02): its glyph and its menu entry. */
const { marked: stopMarked, items: stopMarkItems } = useStopMark('package', () => props.package.id, () => props.complete)
/** The package's "not before" (RD-1240-14): its glyph while it lies ahead, and its menu entries. */
const { pending: startAfter, items: startAfterItems } = usePackageStartAfter(() => props.package, () => props.complete)
/** Its download window (RD-1240-30): a glyph while one applies, and its menu entry. */
const { glyph: windowGlyph, items: windowItems } = usePackageDownloadWindow(() => props.package, () => props.categories, () => props.complete)
const actions = computed(() => [[
  {
    label: t('downloads.package.copy_path_aria'),
    icon: 'i-lucide-folder',
    description: props.package.destination,
    onSelect: () => emit('copyPath', props.package.destination)
  },
  ...(hasArchive.value && props.complete
    ? [{
        label: t('common.actions.extract'),
        icon: 'i-lucide-package-open',
        description: t('downloads.package.extract_title'),
        onSelect: () => emit('extract', props.package.id)
      }]
    : []),
  // Only where it is the answer to something: a package whose verification failed and is
  // sitting on archives nobody is allowed to touch (RD-104-04).
  ...(hasArchive.value && postprocessFailed.value
    ? [{
        label: t('downloads.package.force_extract_aria'),
        icon: 'i-lucide-shield-alert',
        description: t('downloads.package.force_extract_title'),
        onSelect: () => emit('forceExtract', props.package.id)
      }]
    : []),
  ...(stuckCount.value
    ? [{
        label: t('downloads.package.reset_failed'),
        icon: 'i-lucide-rotate-ccw',
        description: t('downloads.package.reset_failed_hint', { count: stuckCount.value }, stuckCount.value),
        onSelect: () => emit('resetFailed', props.package.id)
      }]
    : []),
  // A failed package — a failed or blocked file, or a failed post-processing — can start over
  // from nothing (RD-1390-07); the dialog behind it names what goes.
  ...((stuckCount.value || postprocessFailed.value) && !postprocessing.value
    ? [{
        label: t('downloads.package.reset_all'),
        icon: 'i-lucide-list-restart',
        color: 'error' as const,
        description: t('downloads.package.reset_all_hint'),
        onSelect: () => emit('resetPackage', props.package.id)
      }]
    : []),
  ...stopMarkItems.value,
  ...startAfterItems.value,
  ...windowItems.value
], [
  { label: t('common.actions.copy_links'), icon: 'i-lucide-link', onSelect: () => emit('copyLinks', props.package.id) },
  { label: t('common.export.action'), icon: 'i-lucide-file-down', onSelect: () => emit('export', props.package.id) },
  ...(props.complete
    ? []
    : [{ label: t('downloads.reresolve.action'), icon: 'i-lucide-refresh-cw', description: t('downloads.reresolve.hint'), onSelect: () => emit('reresolve', props.package.id) }]),
  ...(sourcePage.value
    ? [{ label: t('common.actions.open_source_page'), icon: 'i-lucide-external-link', to: sourcePage.value, target: '_blank' }]
    : [])
], ...handOverActions.value, [
  ...(usenet.value && props.package.nzb_import_id
    ? [{ label: t('downloads.package.segments_aria'), icon: 'i-lucide-layers', onSelect: () => { showSegments.value = !showSegments.value } }]
    : []),
  { label: t('downloads.package.postprocess_aria'), icon: 'i-lucide-list-checks', onSelect: () => { void toggleSteps() } },
  { label: t('downloads.package.edit_aria'), icon: 'i-lucide-pencil', onSelect: () => emit('rename', props.package.id) },
  { label: t('downloads.package.storage_aria'), icon: 'i-lucide-files', onSelect: () => emit('storage', props.package.id) }
], [
  { label: t('common.package_groups.open_all'), icon: 'i-lucide-chevrons-up-down', onSelect: () => emit('openAll') },
  { label: t('common.package_groups.close_all'), icon: 'i-lucide-chevrons-down-up', onSelect: () => emit('closeAll') }
], [
  {
    label: t('downloads.package.delete_aria'),
    icon: 'i-lucide-trash-2',
    color: 'error' as const,
    description: t('downloads.package.delete_title'),
    onSelect: () => emit('deletePackage', props.package.id)
  }
]])
const packageControl = computed<'pause' | 'resume' | null>(() => {
  if (props.controlBusy) return props.controlBusy
  if (props.canPause) return 'pause'
  if (props.canResume) return 'resume'
  return null
})

function controlPackage(): void {
  if (packageControl.value === 'pause') emit('pausePackage', props.package.id)
  if (packageControl.value === 'resume') emit('resumePackage', props.package.id)
}
</script>

<template>
  <!--
    The bottom border is dropped while the package is open: its file rows are siblings in the
    flattened stream now, not children, and they carry the frame onward themselves.
  -->
  <section
    class="border bg-elevated transition"
    :class="[props.selection !== 'none' ? 'border-primary' : props.open ? 'border-primary/40' : 'border-muted', props.dragging ? 'opacity-50' : '', props.open ? 'border-b-0' : '', atWork ? 'shadow-[inset_3px_0_0_0_var(--ui-primary)]' : '']"
    @dragover.prevent
    @drop.prevent="emit('drop', props.package.id)"
  >
    <UContextMenu :items="actions">
      <header class="queue-row px-2 py-1.5" :class="props.open ? 'border-b border-muted' : ''">
        <DragHandle
          class="queue-cell-handle grid place-items-center"
          :label="dragTitle"
          :name="props.package.name"
          @dragstart="emit('dragstart', props.package.id)"
          @move="(delta: -1 | 1) => emit('move', props.package.id, delta)"
        />
        <UCheckbox class="queue-cell-select justify-self-center" :model-value="props.selection === 'all' ? true : props.selection === 'some' ? 'indeterminate' : false" :aria-label="rowLabel(t('downloads.package.select_aria'), props.package.name)" @update:model-value="(value: boolean | 'indeterminate') => emit('select', props.package.id, value === true)" />
        <UButton class="queue-cell-expand" :icon="props.open ? 'i-lucide-chevron-down' : 'i-lucide-chevron-right'" size="xs" color="neutral" variant="ghost" :aria-expanded="props.open" :aria-label="props.open ? t('downloads.package.hide_files') : t('downloads.package.show_files')" @click="emit('toggle', props.package.id)" />
        <div class="queue-cell-name flex min-w-0 items-center gap-2 overflow-hidden">
          <h3 class="min-w-0 truncate text-sm font-semibold text-highlighted" :title="props.package.name">{{ props.package.name }}</h3>
          <!-- The row's states are glyphs with their word in a tooltip and as the accessible name:
               a word per state pushed past the name cell into the count beside it. -->
          <UTooltip v-if="stopMarked" :text="t('downloads.stop_mark.glyph_title')">
            <UBadge color="warning" variant="subtle" size="sm" icon="i-lucide-octagon-pause" class="shrink-0" role="img" :aria-label="t('downloads.stop_mark.glyph')" data-testid="stop-mark" />
          </UTooltip>
          <UTooltip v-if="startAfter" :text="t('downloads.start_after.glyph_title', { time: formatMoment(startAfter) })">
            <UBadge color="info" variant="subtle" size="sm" icon="i-lucide-alarm-clock" class="shrink-0" role="img" :aria-label="t('downloads.start_after.glyph')" data-testid="start-after" />
          </UTooltip>
          <UTooltip v-if="windowGlyph" :text="windowGlyph.title">
            <UBadge :color="windowGlyph.closed ? 'warning' : 'neutral'" variant="subtle" size="sm" icon="i-lucide-calendar-clock" class="shrink-0" role="img" :aria-label="t('downloads.window.glyph')" data-testid="download-window" />
          </UTooltip>
          <UTooltip v-if="usenet" :text="t('downloads.package.usenet')">
            <UBadge color="neutral" variant="outline" size="sm" icon="i-lucide-newspaper" class="shrink-0" role="img" :aria-label="t('downloads.package.usenet')" data-testid="package-usenet" />
          </UTooltip>
          <span v-if="showPassword" class="flex shrink-0 items-center gap-1 text-warning" :title="t('downloads.package.password_stored')">
            <UIcon name="i-lucide-key-round" class="size-4" />
            <span v-if="props.package.password" class="max-w-32 truncate font-mono text-xs">{{ props.package.password }}</span>
          </span>
          <UBadge v-if="postprocessing" color="primary" variant="subtle" size="sm" class="numeric shrink-0" :title="props.package.postprocess?.current ?? undefined">{{ stageBadge || t('downloads.postprocess.queue.pending') }}</UBadge>
          <!-- A failure is where the reader wants the reason, so the badge opens the steps that
               carry it — the same panel as the menu's entry (RD-191-11). -->
          <UTooltip v-else-if="postprocessFailed || notUnpacked" :text="notUnpacked ? t('downloads.package.not_unpacked_title') : failedLabel">
            <UButton
              :color="notUnpacked ? 'warning' : 'error'"
              variant="subtle"
              size="xs"
              icon="i-lucide-triangle-alert"
              class="shrink-0"
              :aria-label="failedLabel"
              :aria-expanded="showSteps"
              :data-testid="notUnpacked ? 'not-unpacked' : 'postprocess-failed'"
              @click="toggleSteps"
            />
          </UTooltip>
          <!-- Finished and unpacked are unambiguous enough to be glyphs; the word each dropped
               stays on the badge as its accessible name (RD-109-30). -->
          <UBadge v-else-if="props.complete" color="success" variant="subtle" size="sm" icon="i-lucide-circle-check" class="shrink-0" role="img" :aria-label="t('downloads.package.complete')" :title="t('downloads.package.complete_title')" />
          <UTooltip v-else-if="waitingForParts" :text="t('downloads.package.waiting_for_parts_title')">
            <UBadge color="neutral" variant="subtle" size="sm" icon="i-lucide-hourglass" class="shrink-0" role="img" :aria-label="t('downloads.package.waiting_for_parts')" data-testid="waiting-for-parts" />
          </UTooltip>
          <UBadge v-if="!postprocessing && extraction === 'success'" color="success" variant="outline" size="sm" icon="i-lucide-package-open" class="shrink-0" role="img" :aria-label="t('downloads.package.extracted')" :title="t('downloads.package.extracted_title')" />
          <!-- Handed to a provider (RD-191-13), as an NZB row in the LinkGrabber says it; the badge
               leads to where the job can be watched. -->
          <UTooltip v-if="props.handedOverTo" :text="`${t('downloads.package.handed_over', { provider: props.handedOverTo })} — ${t('downloads.package.handed_over_hint')}`">
            <UButton
              :to="{ name: 'remote-jobs' }"
              icon="i-lucide-cloud"
              color="info"
              variant="subtle"
              size="xs"
              class="shrink-0"
              :aria-label="t('downloads.package.handed_over', { provider: props.handedOverTo })"
              data-testid="package-handed-over"
            />
          </UTooltip>
        </div>
        <!-- One under the other where the state has its column; side by side on the phone's second line. -->
        <div class="queue-cell-state flex min-w-0 items-center gap-2 min-[560px]:block">
        <span class="numeric block truncate text-xs text-muted" :title="finishedTitle">
          {{ finished }}/{{ wantedCount }}
          <template v-if="busyConnections"><span class="text-primary"> · </span><UTooltip :text="connectionsTitle"><span class="inline-flex items-center gap-0.5 align-bottom text-primary" role="img" :aria-label="connectionsTitle" data-testid="package-connections"><UIcon name="i-lucide-cable" class="size-3 shrink-0" />{{ busyConnections.busy }}</span></UTooltip></template>
          <span v-else-if="activeCount" class="text-primary"> · {{ t('downloads.package.active_count', { count: activeCount }) }}</span>
          <span v-if="errorCount" class="text-error"> · {{ t('downloads.package.error_count', { count: errorCount }, errorCount) }}</span>
        </span>
        <PackageQueueLine v-if="props.queueState" :state="props.queueState" :window-title="windowGlyph?.title" />
        </div>
        <!-- A full bar already says 100%; the number beside it is the same statement twice. -->
        <div class="queue-cell-progress items-center gap-2">
          <UProgress :model-value="progress" :get-value-label="() => t('common.a11y.progress_of', { name: props.package.name })" size="xs" class="flex-1" :color="postprocessFailed ? 'error' : 'primary'" />
          <span v-if="progress < 100" class="numeric w-9 text-right text-2xs text-toned">{{ formatPercent(progress) }}</span>
        </div>
        <span class="queue-cell-size min-w-0 text-right">
          <span class="numeric block truncate text-xs text-muted">{{ formatByteProgress(committed, total) }}</span>
          <span v-if="props.packageRate > 0" class="numeric block truncate text-2xs font-medium text-primary"><span role="img" :aria-label="t('downloads.package.rate_aria', { rate: formatRate(props.packageRate) })" data-testid="package-rate">{{ formatRate(props.packageRate) }}</span><span v-if="etaLabel" class="text-toned" role="img" :aria-label="t('downloads.package.eta_aria', { duration: etaLabel })" data-testid="package-eta"> · {{ etaLabel }}</span></span>
        </span>
        <div class="queue-cell-meta min-w-0 items-center gap-1">
          <!-- The category stays editable after the download: changing it moves the package's
               data into the new folder. The priority is history once everything is here. The
               select may shrink with a narrowed column (RD-191-11). -->
          <SearchableSelect v-model="categoryModel" :items="categoryItems" size="xs" class="w-36 min-w-0" :aria-label="t('downloads.package.category_aria')" />
          <UDropdownMenu v-if="!props.complete" :items="priorityActions" :content="{ align: 'end' }">
            <UButton :icon="PRIORITY_ICONS[props.package.priority]" size="xs" color="neutral" variant="ghost" :aria-label="priorityLabel" :title="priorityLabel" />
          </UDropdownMenu>
        </div>
        <div class="queue-cell-actions flex items-center justify-end">
          <UButton v-if="packageControl" :icon="packageControl === 'pause' ? 'i-lucide-pause' : 'i-lucide-play'" size="xs" :color="packageControl === 'resume' ? 'primary' : 'neutral'" variant="ghost" :aria-label="packageControl === 'pause' ? t('downloads.package.pause_all_aria') : t('downloads.package.resume_all_aria')" :title="packageControl === 'pause' ? t('downloads.package.pause_title') : t('downloads.package.resume_title')" :disabled="props.controlBusy !== null" :loading="props.controlBusy !== null" @click="controlPackage" />
          <UDropdownMenu :items="actions" :content="{ align: 'end' }">
            <UButton icon="i-lucide-ellipsis" size="xs" color="neutral" variant="ghost" :aria-label="t('downloads.package.actions_aria')" :title="t('downloads.package.actions_aria')" />
          </UDropdownMenu>
        </div>
      </header>
    </UContextMenu>
    <div v-if="enrichment.length && !props.hideMetadata" class="flex flex-wrap items-center gap-2 border-b border-muted px-3 py-1.5">
      <EnrichmentChips :fields="enrichment" />
    </div>
    <div v-if="showSteps" class="border-b border-muted px-3 py-2">
      <PostprocessSteps :steps="steps" :loading="stepsLoading" />
    </div>
    <div v-if="showSegments && props.package.nzb_import_id" class="border-b border-muted px-3 py-1">
      <NzbFileList :import-id="props.package.nzb_import_id" />
    </div>
  </section>
</template>
