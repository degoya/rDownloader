<script setup lang="ts">
/** A theme at a glance: its page, its cards, its text and its accent (RD-1750-01). */
import type { Swatch } from '@/themes'

defineProps<{ swatch: Swatch }>()
</script>

<template>
  <span class="flex h-4 w-8 shrink-0 self-center overflow-hidden rounded-xs ring ring-accented" aria-hidden="true">
    <span v-for="part in (['ground', 'surface', 'text', 'accent'] as const)" :key="part" class="h-full flex-1" :style="{ background: swatch[part] }" />
  </span>
</template>
