<script setup lang="ts">
/** The list of themes, each family once with its colours beside its name (RD-1750-01). */
import ThemeSwatch from '@/components/ThemeSwatch.vue'
import type { Follow } from '@/composables/appearance'
import type { FamilyItem } from '@/composables/appearanceItems'
import type { Family } from '@/themes'

defineProps<{ items: FamilyItem[] }>()
const family = defineModel<Family | Follow>({ required: true })
</script>

<template>
  <USelect v-model="family" :items="items" value-key="value" icon="i-lucide-swatch-book">
    <template #item-leading="{ item }">
      <ThemeSwatch :swatch="item.swatch" />
    </template>
  </USelect>
</template>
