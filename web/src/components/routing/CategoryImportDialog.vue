<script setup lang="ts">
/**
 * Categories taken over from SABnzbd or NZBGet (RD-1590-04).
 *
 * The person picks `sabnzbd.ini`, a SABnzbd backup or `nzbget.conf`; the service answers what each
 * category would become. A folder on no storage root here is a suggestion the person may change;
 * a category whose name is taken is skipped unless the person merges it into the existing one,
 * and SABnzbd's `*` can only be merged into the default category. Scripts are named, never taken
 * over. The takeover sends the same file again with the choices.
 */
import { computed, reactive, ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'

import type { StorageRoot } from '@/api/types'
import {
  importCategories,
  previewCategoryImport,
  type CategoryImportCandidate,
  type CategoryImportChoice,
  type CategoryImportPreview,
  type CategoryImportStatus,
  type CategoryWithPriority
} from '@/api/categoryImport'
import FormFeedback from '@/components/FormFeedback.vue'
import SearchableSelect from '@/components/SearchableSelect.vue'
import { translateServerMessage } from '@/i18n/server'

const open = defineModel<boolean>('open', { required: true })
const props = defineProps<{ roots: StorageRoot[] }>()
const emit = defineEmits<{ imported: [categories: CategoryWithPriority[]] }>()

const { t } = useI18n()
const file = ref<File | null>(null)
const preview = ref<CategoryImportPreview | null>(null)
/** Per key: taken over or not, how, and where. */
const rows = reactive<Record<string, { chosen: boolean, root: string, path: string }>>({})
const pending = ref(false)
const error = ref<string | null>(null)
const done = ref<{ created: number, merged: number } | null>(null)
const refused = ref<{ name: string, reason: string }[]>([])

const categories = computed(() => preview.value?.categories ?? [])
const rootItems = computed(() => props.roots.map(root => ({ label: root.name, value: root.id })))
const chosenCount = computed(() => categories.value.filter(category => rows[category.key]?.chosen).length)

watch(open, value => { if (!value) reset() })

function reset(): void {
  file.value = null
  preview.value = null
  for (const key of Object.keys(rows)) delete rows[key]
  error.value = null
  done.value = null
  refused.value = []
}

function translated(code: string): string {
  return translateServerMessage({ code, message: code })
}

function statusColor(status: CategoryImportStatus): 'success' | 'neutral' | 'warning' | 'error' {
  switch (status) {
    case 'ready': return 'success'
    case 'outside': return 'warning'
    case 'conflict':
    case 'default_suggestion': return 'neutral'
    default: return 'error'
  }
}

/** A conflict and SABnzbd's `*` are merged into the category here; the rest is created. */
function merges(category: CategoryImportCandidate): boolean {
  return category.status === 'conflict' || category.status === 'default_suggestion'
}

/** The folder can be chosen for a category that is created; a merge keeps the existing one's. */
function folderEditable(category: CategoryImportCandidate): boolean {
  return category.status === 'ready' || category.status === 'outside'
}

function details(category: CategoryImportCandidate): string[] {
  const lines: string[] = []
  lines.push(t('routing.import.postprocess', {
    level: t(`downloads.postprocess.levels.${category.postprocess_level ?? 'inherit'}`)
  }))
  if (category.default_priority) lines.push(t('routing.import.priority', { priority: t(`common.priority.${category.default_priority}`) }))
  if (category.script) lines.push(t('routing.import.script', { script: category.script }))
  if (category.ignored.length) lines.push(t('routing.import.ignored', { fields: category.ignored.join(', ') }))
  return lines
}

async function pick(picked: File | File[] | null | undefined): Promise<void> {
  const next = Array.isArray(picked) ? picked[0] : picked
  if (!next) return
  reset()
  file.value = next
  pending.value = true
  const answer = await previewCategoryImport(next)
  pending.value = false
  if (!answer.ok) {
    error.value = translateServerMessage(answer.message)
    return
  }
  preview.value = answer.data
  for (const category of answer.data.categories) {
    rows[category.key] = {
      chosen: category.selected,
      root: category.storage_root_id ?? '',
      path: category.relative_path
    }
  }
}

function choice(category: CategoryImportCandidate): CategoryImportChoice {
  const row = rows[category.key]
  if (merges(category) || !row) return { key: category.key, action: 'merge' }
  const moved = row.root !== (category.storage_root_id ?? '') || row.path !== category.relative_path
  return moved
    ? { key: category.key, action: 'create', storage_root_id: row.root, relative_path: row.path.trim() }
    : { key: category.key, action: 'create' }
}

async function takeOver(): Promise<void> {
  if (!file.value || !chosenCount.value) return
  const choices = categories.value.filter(category => rows[category.key]?.chosen).map(choice)
  pending.value = true
  error.value = null
  const answer = await importCategories(file.value, choices)
  pending.value = false
  if (!answer.ok) {
    error.value = translateServerMessage(answer.message)
    return
  }
  const names = new Map(categories.value.map(category => [category.key, category.name]))
  refused.value = answer.data.refused.map(entry => ({ name: names.get(entry.key) ?? entry.key, reason: translated(entry.code) }))
  done.value = { created: answer.data.created.length, merged: answer.data.merged.length }
  file.value = null
  emit('imported', [...answer.data.created, ...answer.data.merged])
}
</script>

<template>
  <UModal v-model:open="open" :title="t('routing.import.title')" :description="t('routing.import.description')" :ui="{ content: 'max-w-3xl' }">
    <template #body>
      <div class="space-y-4" data-testid="category-import">
        <div class="flex flex-wrap items-center gap-3">
          <UFileUpload
            v-slot="{ open: choose }"
            :model-value="null"
            accept=".ini,.conf,.zip"
            reset
            :dropzone="false"
            data-testid="category-import-file"
            @update:model-value="pick"
          >
            <UButton icon="i-lucide-file-search" color="neutral" variant="outline" :label="t('routing.import.pick')" :loading="pending && !preview" @click="choose()" />
          </UFileUpload>
          <span v-if="preview && file" class="truncate text-sm text-muted">{{ t('routing.import.from', { file: file.name }) }}</span>
        </div>
        <FormFeedback :error="error" />

        <template v-if="preview && !done">
          <p class="text-sm text-toned">{{ t('routing.import.found', { count: categories.length }, categories.length) }}</p>
          <ul v-if="categories.length" class="divide-y divide-muted border border-muted" data-testid="category-import-preview">
            <li v-for="category in categories" :key="category.key" class="flex flex-wrap items-start gap-3 p-3" data-import-row>
              <UCheckbox
                v-if="rows[category.key]"
                v-model="rows[category.key]!.chosen"
                :disabled="category.status === 'refused'"
                :aria-label="t(merges(category) ? 'routing.import.select_merge' : 'routing.import.select', { name: category.name })"
              />
              <div class="min-w-0 flex-1 space-y-1">
                <p class="text-sm font-medium text-highlighted">{{ category.status === 'default_suggestion' ? t('routing.import.default_name') : category.name }}</p>
                <p v-if="category.source_folder" class="truncate font-mono text-xs text-muted">{{ category.source_folder }}</p>
                <p v-if="category.existing" class="text-xs text-toned">
                  {{ t('routing.import.existing', { name: category.existing.name, path: category.existing.relative_path || '.' }) }}
                </p>
                <div v-if="folderEditable(category) && rows[category.key]" class="grid gap-2 sm:grid-cols-2">
                  <SearchableSelect v-model="rows[category.key]!.root" :items="rootItems" size="sm" :aria-label="t('routing.import.root', { name: category.name })" />
                  <UInput v-model="rows[category.key]!.path" size="sm" class="font-mono" :aria-label="t('routing.import.path', { name: category.name })" />
                </div>
                <p v-for="line in details(category)" :key="line" class="text-xs text-muted">{{ line }}</p>
                <p v-if="category.reason" class="text-xs text-error">{{ translated(category.reason) }}</p>
                <p v-for="hint in category.hints" :key="hint" class="text-xs text-warning">{{ translated(hint) }}</p>
              </div>
              <UBadge size="sm" :color="statusColor(category.status)" variant="subtle">{{ t(`routing.import.status.${category.status}`) }}</UBadge>
            </li>
          </ul>
        </template>

        <template v-if="done">
          <p class="text-sm text-toned" data-testid="category-import-done">
            {{ t('routing.import.done', { created: done.created, merged: done.merged }) }}
          </p>
          <p v-for="entry in refused" :key="entry.name" class="text-xs text-error">{{ t('routing.import.not_taken', { name: entry.name, reason: entry.reason }) }}</p>
        </template>
      </div>
    </template>
    <template #footer>
      <UButton color="neutral" variant="outline" :label="t('routing.import.close')" @click="open = false" />
      <UButton
        v-if="preview && !done"
        color="primary"
        icon="i-lucide-folder-input"
        :label="t('routing.import.confirm', { count: chosenCount }, chosenCount)"
        :disabled="!chosenCount"
        :loading="pending"
        data-testid="category-import-confirm"
        @click="takeOver"
      />
    </template>
  </UModal>
</template>
