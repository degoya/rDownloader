<script setup lang="ts">
/**
 * The assistant's first screen on an installation nobody set up: both ways in, side by side and
 * equally large (RD-1720-06). Nothing is chosen beforehand.
 */
import { useI18n } from 'vue-i18n'

const emit = defineEmits<{ fresh: [], restore: [] }>()
const { t } = useI18n()

const WAYS = [
  { key: 'fresh', icon: 'i-lucide-sparkles', go: () => emit('fresh') },
  { key: 'restore', icon: 'i-lucide-archive-restore', go: () => emit('restore') }
] as const
</script>

<template>
  <section aria-labelledby="wizard-start-title">
    <h2 id="wizard-start-title" class="mb-5 text-lg font-semibold text-highlighted">{{ t('wizard.start.title') }}</h2>
    <div class="grid gap-4 sm:grid-cols-2">
      <UButton
        v-for="way in WAYS"
        :key="way.key"
        color="neutral"
        variant="outline"
        class="h-full flex-col items-start justify-start gap-3 whitespace-normal p-5 text-start"
        :data-testid="`wizard-start-${way.key}`"
        @click="way.go()"
      >
        <UIcon :name="way.icon" class="size-7 text-primary" />
        <span class="text-base font-semibold text-highlighted">{{ t(`wizard.start.${way.key}.title`) }}</span>
        <span class="text-sm font-normal leading-6 text-muted">{{ t(`wizard.start.${way.key}.description`) }}</span>
      </UButton>
    </div>
  </section>
</template>
