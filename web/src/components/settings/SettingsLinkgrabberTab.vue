<script setup lang="ts">
/**
 * The LinkGrabber's own page (RD-1120-23): what it drops before a link reaches it, how it opens
 * DLC containers, and whether it groups copies of one file as mirrors. The excluded domains and
 * DLC were the "Collector" sub-tab of *Storage & rules*, mirror detection a switch on *General*;
 * the display switches for its rows are on *Interface › Display*. The LinkFilter rules
 * (RD-1240-09) are its own card here: they decide what an arriving link becomes, which is the
 * question this page answers, and they save on their own rather than with the settings.
 *
 * One card per tab (RD-1240-26; owner, 2026-10-10): *General* holds the switches that apply to
 * every link — mirrors, duplicates in the history and the check at the hoster —, the start of
 * Click'n'Load links (RD-1730-04) and the package hand-over to a remote
 * provider (RD-1440-07), then the blocklist, the containers and the LinkFilter rules, each the
 * subject somebody comes to the page with.
 */
import { computed } from 'vue'
import { useI18n } from 'vue-i18n'

import type { LinkCheckSettings } from '@/api/linkCheckSettings'
import type { PackageHandOverSettings } from '@/api/packageHandOver'
import type { Settings } from '@/api/types'
import SectionHeader from '@/components/SectionHeader.vue'
import SettingsLinkFilters from '@/components/settings/SettingsLinkFilters.vue'
import SettingsPage from '@/components/settings/SettingsPage.vue'

const settings = defineModel<Settings>({ required: true })
/** Owned by the settings view, which keeps it in the address. */
const activeTab = defineModel<string>('subTab', { default: 'general' })
const { t } = useI18n()

/** An empty field means "the built-in service", which the API stores as `null`. */
const endpoint = computed({
  get: () => settings.value.dlc_service_endpoint ?? '',
  set: (value: string) => {
    settings.value.dlc_service_endpoint = value.trim() ? value : null
  }
})

/**
 * The package hand-over's two switches (RD-1440-07), both on by default: whether the package
 * menu offers it, and whether what was handed over leaves the LinkGrabber. Read through a cast
 * until the schema is regenerated; a document without them reads as the default.
 */
function handOverSwitch(key: 'linkgrabber_hand_over_enabled' | 'linkgrabber_hand_over_remove_links') {
  return computed({
    get: () => (settings.value as PackageHandOverSettings)[key] !== false,
    set: (value: boolean) => { (settings.value as PackageHandOverSettings)[key] = value }
  })
}
const handOverEnabled = handOverSwitch('linkgrabber_hand_over_enabled')
const handOverRemoves = handOverSwitch('linkgrabber_hand_over_remove_links')

/** The check at the hoster without an account (RD-1640-02); a document without it reads as on. */
const checkAtHoster = computed({
  get: () => (settings.value as LinkCheckSettings).check_links_at_hoster !== false,
  set: (value: boolean) => { (settings.value as LinkCheckSettings).check_links_at_hoster = value }
})

/** Click'n'Load links that start by themselves (RD-1730-04); a document without it reads as off. */
const clickAndLoadStarts = computed({
  get: () => settings.value.click_and_load_autostart === true,
  set: (value: boolean) => { settings.value.click_and_load_autostart = value }
})

const FORMAT_KEYS = ['one_per_line', 'comments', 'www', 'subdomains'] as const
</script>

<template>
  <SettingsPage v-model:sub-tab="activeTab" section="linkgrabber">
    <template #general>
      <UCard as="section" :ui="{ body: 'grid gap-4' }">
        <UFormField data-settings-anchor="linkgrabber.mirrors" :label="t('settings.mirrors.label')" :description="t('settings.mirrors.description')" orientation="horizontal">
          <USwitch v-model="settings.mirror_detection" />
        </UFormField>
        <!-- The queue is always compared; the history only on request (RD-1240-14). -->
        <UFormField data-settings-anchor="linkgrabber.duplicates_history" :label="t('settings.duplicates_history.label')" :description="t('settings.duplicates_history.description')" orientation="horizontal">
          <USwitch v-model="settings.duplicates_include_history" data-testid="duplicates-include-history" />
        </UFormField>
        <!-- Asked only about links no account can check; the text says who sees the address (RD-1640-02). -->
        <UFormField data-settings-anchor="linkgrabber.check_at_hoster" :label="t('settings.check_at_hoster.label')" :description="t('settings.check_at_hoster.description')" orientation="horizontal">
          <USwitch v-model="checkAtHoster" data-testid="check-links-at-hoster" />
        </UFormField>
        <!-- Off by default; the warning stands there before the switch is used (RD-1730-04). -->
        <UFormField data-settings-anchor="linkgrabber.click_and_load_autostart" :label="t('settings.click_and_load_autostart.label')" orientation="horizontal">
          <template #description>
            {{ t('settings.click_and_load_autostart.description') }}
            <span class="mt-1 block text-warning">{{ t('settings.click_and_load_autostart.warning') }}</span>
          </template>
          <USwitch v-model="clickAndLoadStarts" data-testid="click-and-load-autostart" />
        </UFormField>
        <!-- A package's links to a remote provider's account instead of the queue (RD-1440-07). -->
        <USeparator />
        <div data-settings-anchor="linkgrabber.hand_over" class="space-y-4">
          <SectionHeader
            :eyebrow="t('settings.collector.package_hand_over.eyebrow')"
            :title="t('settings.collector.package_hand_over.title')"
            :description="t('settings.collector.package_hand_over.description')"
            level="sub"
          />
          <UFormField :label="t('settings.collector.package_hand_over.enabled.label')" :description="t('settings.collector.package_hand_over.enabled.description')" orientation="horizontal">
            <USwitch v-model="handOverEnabled" data-testid="package-hand-over-enabled" />
          </UFormField>
          <UFormField :label="t('settings.collector.package_hand_over.remove.label')" :description="t('settings.collector.package_hand_over.remove.description')" orientation="horizontal">
            <USwitch v-model="handOverRemoves" data-testid="package-hand-over-remove" />
          </UFormField>
        </div>
      </UCard>
    </template>
    <template #blocklist>
      <UCard as="section" data-settings-anchor="linkgrabber.blocklist" :ui="{ body: 'grid gap-4 md:grid-cols-2' }">
        <div class="space-y-4">
          <div>
            <SectionHeader
              :eyebrow="t('settings.collector.eyebrow')"
              :title="t('settings.collector.title')"
              :description="t('settings.collector.description')"
              level="sub"
            />
          </div>
          <UFormField
            data-settings-anchor="linkgrabber.excluded_domains"
            :label="t('settings.collector.excluded_domains.label')"
            :description="t('settings.collector.excluded_domains.description')"
          >
            <UInput v-model="settings.excluded_domains_file" icon="i-lucide-shield-ban" placeholder="/config/excluded_domains.txt" class="w-full font-mono" />
          </UFormField>
        </div>
        <div class="space-y-3 border border-muted bg-elevated p-4">
          <p class="text-sm font-medium text-highlighted">{{ t('settings.collector.format.title') }}</p>
          <ul class="space-y-1.5 text-xs leading-5 text-muted">
            <li v-for="key in FORMAT_KEYS" :key="key" class="flex items-start gap-2">
              <UIcon name="i-lucide-dot" class="mt-0.5 size-4 shrink-0 text-primary" />
              <span>{{ t(`settings.collector.format.${key}`) }}</span>
            </li>
          </ul>
          <pre class="overflow-x-auto border border-muted bg-default p-3 font-mono text-2xs leading-5 text-muted"># {{ t('settings.collector.format.sample_comment') }}
example.com
www.tracker.example
ads.example.org</pre>
        </div>
      </UCard>
    </template>
    <template #containers>
      <UCard as="section" data-settings-anchor="linkgrabber.dlc">
        <div class="space-y-4">
          <div>
            <SectionHeader
              :eyebrow="t('settings.collector.dlc.eyebrow')"
              :title="t('settings.collector.dlc.title')"
              :description="t('settings.collector.dlc.description')"
              level="sub"
            />
          </div>
          <UFormField :label="t('settings.collector.dlc.enabled.label')" orientation="horizontal" class="border-t border-muted pt-4">
            <template #description>
              {{ t('settings.collector.dlc.enabled.description') }}
              <span v-if="settings.dlc_service_enabled" class="mt-1 block text-warning">{{ t('settings.collector.dlc.enabled.warning') }}</span>
            </template>
            <USwitch v-model="settings.dlc_service_enabled" />
          </UFormField>
          <UFormField
            :label="t('settings.collector.dlc.endpoint.label')"
            :description="t('settings.collector.dlc.endpoint.description')"
          >
            <UInput
              v-model="endpoint"
              icon="i-lucide-link"
              :disabled="!settings.dlc_service_enabled"
              placeholder="http://service.jdownloader.org/dlcrypt/service.php"
              class="w-full font-mono"
            />
          </UFormField>
        </div>
      </UCard>
    </template>
    <template #filters>
      <SettingsLinkFilters />
    </template>
  </SettingsPage>
</template>
