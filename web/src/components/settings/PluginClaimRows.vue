<script setup lang="ts">
/**
 * A plugin's claims as rows of a description list, one per kind (RD-1650-29): the install preview
 * shows all of them this way and, above, the ones an update adds.
 *
 * A generic plugin claims hundreds of hosts; each row shows the first ones and the rest are one
 * click away, as on the plugin's card.
 */
import { ref } from 'vue'
import { useI18n } from 'vue-i18n'

import type { ClaimGroup } from './pluginPermissions'

defineProps<{
  groups: ClaimGroup[]
  /** The rows are what an update adds, marked as such. */
  added?: boolean
}>()

const { t } = useI18n()
const SHOWN = 12
const unfolded = ref<string[]>([])

const isUnfolded = (group: ClaimGroup): boolean => unfolded.value.includes(group.kind)
const shown = (group: ClaimGroup): string[] => isUnfolded(group) ? group.entries : group.entries.slice(0, SHOWN)

function toggle(group: ClaimGroup): void {
  unfolded.value = isUnfolded(group)
    ? unfolded.value.filter(kind => kind !== group.kind)
    : [...unfolded.value, group.kind]
}

function color(group: ClaimGroup, added: boolean): 'error' | 'warning' | 'neutral' {
  if (added) return 'error'
  return group.kind === 'granted' || group.kind === 'kind_access' ? 'warning' : 'neutral'
}
</script>

<template>
  <template v-for="group in groups" :key="group.kind">
    <dt class="pt-1.5 text-xs text-muted sm:pt-0.5">{{ group.label }}</dt>
    <dd class="flex min-w-0 flex-wrap items-center gap-1" :data-claims="group.kind">
      <UBadge
        v-for="entry in shown(group)"
        :key="entry"
        class="max-w-full break-all"
        :color="color(group, added)"
        :variant="added ? 'subtle' : 'outline'"
        :icon="added ? 'i-lucide-shield-alert' : undefined"
      >
        {{ entry }}
      </UBadge>
      <UButton
        v-if="group.entries.length > SHOWN"
        size="xs"
        color="neutral"
        variant="link"
        :aria-expanded="isUnfolded(group)"
        :label="isUnfolded(group) ? t('plugins.card.fewer_hosts') : t('plugins.card.more_hosts', { count: group.entries.length - SHOWN })"
        @click="toggle(group)"
      />
    </dd>
  </template>
</template>
