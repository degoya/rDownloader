<script setup lang="ts">
import { computed } from 'vue'
import { useI18n } from 'vue-i18n'

import ThemeFamilySelect from '@/components/ThemeFamilySelect.vue'
import ThemeSwatch from '@/components/ThemeSwatch.vue'
import { FOLLOW_SERVER, useAppearance } from '@/composables/appearance'
import { useAppearanceItems, useThemeChoice, type BrightnessItem, type FamilyItem } from '@/composables/appearanceItems'
import { languageItems, setLocale, type AppLocale } from '@/i18n'

const props = defineProps<{ collapsed?: boolean }>()
const { t, locale } = useI18n()
const { theme } = useAppearance()
const { familyItems: allFamilies, brightnessItems: allBrightnesses, followedTheme, followedBrightness } = useAppearanceItems()
const { family, brightness, following } = useThemeChoice(theme)
/** The full wording is cut off in the sidebar's width, so here the service's own is named shortly. */
const familyItems = computed<FamilyItem[]>(() => allFamilies.value.map(item => item.value === FOLLOW_SERVER
  ? { ...item, label: t('common.preferences.follow_server_short', { name: followedTheme.value }) }
  : item))
const brightnessItems = computed<BrightnessItem[]>(() => allBrightnesses(following.value).map(item => item.value === FOLLOW_SERVER
  ? { ...item, label: t('common.preferences.follow_server_short', { name: followedBrightness.value }) }
  : item))

const localeItems = computed(() => languageItems(t))
const localeModel = computed({
  get: () => locale.value as AppLocale,
  set: (value: AppLocale) => setLocale(value)
})
const brightnessIcon = computed(() => brightnessItems.value.find(item => item.value === brightness.value)?.icon ?? 'i-lucide-monitor')
const checkbox = 'checkbox' as const
/** The themes are a list of their own: beside the languages they would outgrow a low window. */
const menuItems = computed(() => [
  localeItems.value.map(item => ({ label: item.label, icon: 'i-lucide-languages', onSelect: () => setLocale(item.value), checked: item.value === locale.value, type: checkbox })),
  [{
    label: t('common.preferences.theme'),
    icon: 'i-lucide-swatch-book',
    children: familyItems.value.map(item => ({ label: item.label, slot: 'family' as const, swatch: item.swatch, onSelect: () => { family.value = item.value }, checked: item.value === family.value, type: checkbox }))
  }],
  brightnessItems.value.map(item => ({ label: item.label, icon: item.icon, onSelect: () => { brightness.value = item.value }, checked: item.value === brightness.value, type: checkbox }))
])
</script>

<template>
  <!-- One menu for every choice on the rail, so its face is a gear — not the theme icon, which
       promised only half of what is behind it, and not the navigation's settings icon either,
       because this is not the settings page (RD-110-32). -->
  <div v-if="props.collapsed" class="flex justify-center py-1">
    <UDropdownMenu :items="menuItems">
      <UButton
        icon="i-lucide-settings-2"
        size="xs"
        color="neutral"
        variant="ghost"
        :aria-label="t('common.preferences.language_and_theme')"
        :title="t('common.preferences.language_and_theme')"
      />
      <template #family-leading="{ item }">
        <ThemeSwatch v-if="'swatch' in item" :swatch="item.swatch" />
      </template>
    </UDropdownMenu>
  </div>
  <!-- One per row: side by side each select kept 20-30 px for its value, and "English",
       "Français" and "Dunkel" were cut to their first letters (RD-120-53). No inset of their
       own: they span the footer's width, edge to edge with the separator above (RD-120-61). -->
  <div v-else class="grid grid-cols-1 gap-1 pb-2">
    <USelect v-model="localeModel" :items="localeItems" value-key="value" size="xs" icon="i-lucide-languages" :aria-label="t('common.preferences.language')" />
    <ThemeFamilySelect v-model="family" :items="familyItems" size="xs" :aria-label="t('common.preferences.theme')" />
    <USelect v-model="brightness" :items="brightnessItems" value-key="value" size="xs" :icon="brightnessIcon" :aria-label="t('common.preferences.brightness')" />
  </div>
</template>
