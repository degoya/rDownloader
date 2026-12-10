<script setup lang="ts">
/**
 * The shell of a settings page (RD-1560-36): its header and, where the section has sub-tabs
 * (`SETTINGS_SUB_TABS`), the one `UTabs` block, each tab drawn by the page's slot of the tab's
 * name. The default slot follows: a section without sub-tabs is drawn there, and one with them
 * puts there what belongs to no tab (its dialogs).
 *
 * Eighteen pages wrote the same block out — `variant="pill"`, `:unmount-on-hide="false"` so a
 * tab's half-typed form survives a switch, the full width — and the header beside it. The page
 * keeps what is its own: the active tab, owned by the settings view through the address
 * (`useSettingsSubTab`), the counts in the badges, and the slots.
 *
 * - `#actions` sits right of the header, wrapping under it on a narrow window.
 * - `#intro` follows the header text inside the header (a cross link).
 * - `#notices` stands between the header and the tabs, so an alert answers on every tab.
 */
import { computed } from 'vue'
import { useI18n } from 'vue-i18n'

import SectionHeader from '@/components/SectionHeader.vue'
import { subTabItems } from '@/composables/useSettingsSubTab'
import { settingsSubTabs } from '@/settingsSections'

const props = withDefaults(defineProps<{
  /** The section: picks the sub-tabs and, unless `heading` names another, the header text. */
  section: string
  /** The catalogue prefix of the header's eyebrow, title and description. */
  heading?: string | undefined
  /** A count per sub-tab, shown in its badge. */
  badges?: Partial<Record<string, number | undefined>>
}>(), { heading: undefined, badges: () => ({}) })

/** The open sub-tab; the page passes on what the settings view keeps in the address. */
const activeTab = defineModel<string>('subTab')
const { t } = useI18n()

const prefix = computed(() => props.heading ?? `settings.headers.${props.section}`)
const items = computed(() => subTabItems(props.section, t, props.badges))
/** The tabs' slot names, which are their values. */
const tabs = computed(() => settingsSubTabs(props.section).map(tab => tab.value))
</script>

<template>
  <div class="w-full space-y-6">
    <header v-if="$slots.actions" class="flex flex-wrap items-start justify-between gap-4">
      <div>
        <SectionHeader :eyebrow="t(`${prefix}.eyebrow`)" :title="t(`${prefix}.title`)" :description="t(`${prefix}.description`)" level="page" />
        <slot name="intro" />
      </div>
      <slot name="actions" />
    </header>
    <header v-else>
      <SectionHeader :eyebrow="t(`${prefix}.eyebrow`)" :title="t(`${prefix}.title`)" :description="t(`${prefix}.description`)" level="page" />
      <slot name="intro" />
    </header>
    <slot name="notices" />
    <UTabs
      v-if="items.length"
      v-model="activeTab"
      :items="items"
      :unmount-on-hide="false"
      variant="pill"
      class="w-full"
    >
      <template v-for="tab in tabs" :key="tab" #[tab]>
        <slot :name="tab" />
      </template>
    </UTabs>
    <slot />
  </div>
</template>
