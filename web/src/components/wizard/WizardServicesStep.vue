<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { useI18n } from 'vue-i18n'

import type { Provider, StorageRoot } from '@/api/types'
import CategoryImportDialog from '@/components/routing/CategoryImportDialog.vue'
import AccountImportDialog from '@/components/settings/AccountImportDialog.vue'
import ExtensionPairingModal from '@/components/settings/ExtensionPairingModal.vue'
import SettingsAccountsTab from '@/components/settings/SettingsAccountsTab.vue'
import SettingsUsenetTab from '@/components/settings/SettingsUsenetTab.vue'
import UsenetServerImportDialog from '@/components/settings/UsenetServerImportDialog.vue'
import { useExtensionConnection } from '@/composables/useExtensionConnection'
import { useRestartAction } from '@/composables/useRestartStatus'
import { providerText } from '@/i18n/plugins'
import { useProvidersStore, useStorageRootsStore } from '@/stores/sharedResources'

/** Something "Your services" installed runs only from the next start (RD-170-12). */
defineProps<{ restartRequired?: boolean }>()
const emit = defineEmits<{ 'choose-services': [] }>()
const { t } = useI18n()
const activeTab = ref('accounts')
const tabItems = ref([
  { value: 'accounts', label: t('wizard.services.accounts_tab'), icon: 'i-lucide-key-square' },
  { value: 'usenet', label: t('wizard.services.usenet_tab'), icon: 'i-lucide-network' }
])

const providers = ref<Provider[]>([])
/** Set once the provider list has been read, so an empty one is said and not waited on. */
const providersLoaded = ref(false)
/**
 * Providers an account can be created for. Empty when "Your services" installed none that takes
 * one (RD-160-05): then the step says so and leads back, instead of offering an empty picker.
 */
const accountProviders = computed(() => providers.value.filter(provider => provider.credentials !== 'none'))
const chooseActions = computed(() => [{
  label: t('wizard.services.choose_services'),
  icon: 'i-lucide-layout-grid',
  color: 'neutral' as const,
  variant: 'outline' as const,
  onClick: () => emit('choose-services')
}])
const pairingOpen = ref(false)
/** The restart the box asks for, right there (RD-1240-32). */
const { action: restartAction } = useRestartAction()
const restartActions = computed(() => [restartAction()])
/**
 * The providers whose account can take over the browser's sign-in (a `cookie_scope_host`), which
 * only a paired extension delivers (RD-150-17). Named in the hint, so the reader knows whether it
 * concerns them before an account waits for a session that cannot arrive.
 */
const browserSessionProviders = computed(() => providers.value
  .filter(provider => provider.credentials !== 'none' && provider.cookie_scope_host)
  .map(provider => providerText(provider.slug, 'name') ?? provider.display_name))
const { connected } = useExtensionConnection(isConnected => browserSessionProviders.value.length > 0 && !isConnected)
const pairingActions = computed(() => [{
  label: t('captcha.widget.extension_setup'),
  icon: 'i-lucide-puzzle',
  color: 'neutral' as const,
  variant: 'outline' as const,
  onClick: () => { pairingOpen.value = true }
}])

/**
 * "Take over from another program?" (RD-1590-03): one hint above the tabs with a button per
 * source, each opening the very dialog the settings use. Closing it saves nothing and asks
 * nothing; a re-run of the wizard shows it again.
 */
const importHintOpen = ref(true)
const accountImport = ref<InstanceType<typeof AccountImportDialog> | null>(null)
const usenetImportOpen = ref(false)
const categoryImportOpen = ref(false)
const roots = ref<StorageRoot[]>([])
const importedCategories = ref(0)
/** Remounts the tabs after a takeover, so their lists read the new entries. */
const tabsVersion = ref(0)
const importActions = computed(() => [
  {
    label: t('wizard.services.import_accounts'),
    icon: 'i-lucide-key-square',
    color: 'neutral' as const,
    variant: 'outline' as const,
    onClick: () => accountImport.value?.show()
  },
  {
    label: t('wizard.services.import_usenet'),
    icon: 'i-lucide-network',
    color: 'neutral' as const,
    variant: 'outline' as const,
    onClick: () => { usenetImportOpen.value = true }
  },
  {
    label: t('wizard.services.import_categories'),
    icon: 'i-lucide-folder-tree',
    color: 'neutral' as const,
    variant: 'outline' as const,
    onClick: () => { categoryImportOpen.value = true }
  }
])

function afterImport(tab: 'accounts' | 'usenet'): void {
  tabsVersion.value++
  activeTab.value = tab
}

function afterCategoryImport(categories: unknown[]): void {
  importedCategories.value += categories.length
}

onMounted(async () => {
  void useStorageRootsStore().fetchRoots().then((response) => {
    if (response.data) roots.value = response.data
  })
  const response = await useProvidersStore().fetchProviders()
  if (response.data) providers.value = response.data
  providersLoaded.value = true
})
</script>

<template>
  <div class="space-y-5">
    <p class="max-w-3xl text-sm leading-6 text-muted">{{ t('wizard.services.intro') }}</p>
    <UAlert
      v-if="restartRequired"
      color="warning"
      icon="i-lucide-rotate-ccw"
      :title="t('wizard.services.restart_required_title')"
      :description="t('wizard.services.restart_required')"
      :actions="restartActions"
      data-testid="services-restart-required"
    />
    <UAlert
      v-if="browserSessionProviders.length && !connected"
      color="warning"
      icon="i-lucide-puzzle"
      :title="t('wizard.services.extension_title')"
      :description="t('wizard.services.extension_hint', { providers: browserSessionProviders.join(', ') })"
      :actions="pairingActions"
      data-testid="services-extension-hint"
    />
    <UAlert
      v-if="providersLoaded && !accountProviders.length"
      color="info"
      icon="i-lucide-layout-grid"
      :title="t('wizard.services.no_providers_title')"
      :description="t('wizard.services.no_providers')"
      :actions="chooseActions"
      data-testid="services-no-providers"
    />
    <UAlert
      v-if="importHintOpen"
      color="neutral"
      variant="subtle"
      icon="i-lucide-import"
      :title="t('wizard.services.import_title')"
      :description="t('wizard.services.import_hint')"
      :actions="importActions"
      close
      data-testid="services-import-hint"
      @update:open="importHintOpen = false"
    />
    <UAlert
      v-if="importedCategories"
      color="success"
      icon="i-lucide-folder-check"
      :description="t('wizard.services.import_categories_done', { count: importedCategories }, importedCategories)"
      data-testid="services-import-categories-done"
    />
    <AccountImportDialog ref="accountImport" hide-button @imported="afterImport('accounts')" />
    <UsenetServerImportDialog v-model:open="usenetImportOpen" @imported="afterImport('usenet')" />
    <CategoryImportDialog v-model:open="categoryImportOpen" :roots="roots" @imported="afterCategoryImport" />
    <ExtensionPairingModal v-model:open="pairingOpen" />
    <UTabs :key="tabsVersion" v-model="activeTab" :items="tabItems" variant="link" :unmount-on-hide="false">
      <template #content="{ item }">
        <div>
          <SettingsAccountsTab v-if="item.value === 'accounts'" hide-header />
          <SettingsUsenetTab v-else hide-header />
        </div>
      </template>
    </UTabs>
  </div>
</template>
