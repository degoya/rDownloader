<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { useI18n } from 'vue-i18n'

import { api, responseError } from '@/api/client'
import type { CategoryRule, Settings, StorageRoot } from '@/api/types'
import RoutingBackupButtons from '@/components/routing/RoutingBackupButtons.vue'
import CategoryImportDialog from '@/components/routing/CategoryImportDialog.vue'
import RoutingCategories from '@/components/routing/RoutingCategories.vue'
import RoutingCategoryRules from '@/components/routing/RoutingCategoryRules.vue'
import RoutingStorageRoots from '@/components/routing/RoutingStorageRoots.vue'
import StorageActivityCard from '@/components/storage/StorageActivityCard.vue'
import SettingsDocumentGate from '@/components/settings/SettingsDocumentGate.vue'
import SettingsPage from '@/components/settings/SettingsPage.vue'
import SettingsStorageCapacityCard from '@/components/settings/SettingsStorageCapacityCard.vue'
import { useFetchState } from '@/composables/useFetchState'
import { useCategories } from '@/stores/categories'
import { useStorageRootsStore } from '@/stores/sharedResources'

const { t } = useI18n()
const settings = defineModel<Settings>({ required: true })
/**
 * Owned by the parent: the storage roots, which carry the global storage capacity (RD-1120-21),
 * need the settings save bar.
 */
const activeTab = defineModel<string>('subTab', { required: true })
const roots = ref<StorageRoot[]>([])
const { categories, fetchCategories } = useCategories()
const rules = ref<CategoryRule[]>([])
/** Categories taken over from SABnzbd or NZBGet (RD-1590-04). */
const importOpen = ref(false)
/** One fetch feeds all three list sub-tabs, so one state describes all three (RD-104-07). */
const { loading, loadError, load } = useFetchState()

/** Counts live in the tab badges so nothing is hidden behind a tab the user has not opened. */
const tabBadges = computed(() => ({
  roots: roots.value.length,
  categories: categories.value.length,
  rules: rules.value.length
}))

onMounted(() => void load(refresh))

async function refresh(): Promise<string | null> {
  const [rootResponse, categoryResponse, ruleResponse] = await Promise.all([
    useStorageRootsStore().fetchRoots(),
    fetchCategories(),
    api.GET('/api/v1/category-rules')
  ])
  if (rootResponse.data) roots.value = rootResponse.data
  if (ruleResponse.data) rules.value = ruleResponse.data
  // Any of the three failing means at least one sub-tab would otherwise print "none
  // configured" over a list it never received.
  const failed = [rootResponse, categoryResponse, ruleResponse].find(response => !response.data)
  return failed ? responseError(failed) : null
}

/**
 * Deleting a category also removes its rules server-side (and detaches hotfolders, which the
 * hotfolders page reloads for itself when it is opened).
 */
async function reloadDependents(): Promise<void> {
  const ruleResponse = await api.GET('/api/v1/category-rules')
  if (ruleResponse.data) rules.value = ruleResponse.data
}
</script>

<template>
  <SettingsPage v-model:sub-tab="activeTab" section="routing" heading="routing.header" :badges="tabBadges">
    <template #actions>
      <!-- Level with the end of the header text, as it stood before the shell. -->
      <RoutingBackupButtons class="self-end" @imported="refresh" />
    </template>
    <template #roots>
      <div class="space-y-4">
        <RoutingStorageRoots v-model="roots" :loading="loading" :load-error="loadError" />
        <SettingsDocumentGate>
          <SettingsStorageCapacityCard v-model="settings" />
        </SettingsDocumentGate>
        <StorageActivityCard />
      </div>
    </template>
    <template #categories>
      <div class="space-y-3">
        <div class="flex justify-end">
          <UButton
            icon="i-lucide-folder-input"
            color="neutral"
            variant="outline"
            :label="t('routing.import.open')"
            :disabled="!roots.length"
            data-testid="category-import-open"
            @click="importOpen = true"
          />
        </div>
        <RoutingCategories v-model="categories" :roots="roots" :loading="loading" :load-error="loadError" @removed="reloadDependents" />
      </div>
      <CategoryImportDialog v-model:open="importOpen" :roots="roots" @imported="() => fetchCategories()" />
    </template>
    <template #rules>
      <RoutingCategoryRules v-model="rules" :categories="categories" :loading="loading" :load-error="loadError" />
    </template>
  </SettingsPage>
</template>
