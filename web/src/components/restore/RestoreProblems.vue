<script setup lang="ts">
/** The findings of a restore's check, each with its examples (RD-160-03). */
import { useI18n } from 'vue-i18n'

import type { RestoreProblem } from '@/api/types'
import { restoreProblemText } from '@/components/restore/restoreText'

defineProps<{ problems: RestoreProblem[] }>()
const { t } = useI18n()
</script>

<template>
  <ul class="divide-y divide-muted border border-muted">
    <li v-for="problem in problems" :key="`${problem.severity}:${problem.code}`" class="space-y-1 p-3 text-sm">
      <div class="flex items-start gap-2">
        <UBadge class="shrink-0" :color="problem.severity === 'error' ? 'error' : 'warning'" variant="subtle">
          {{ t(`system.backup.full_restore.test.severity.${problem.severity}`) }}
        </UBadge>
        <span class="text-toned">{{ restoreProblemText(problem) }}</span>
      </div>
      <p v-for="example in problem.examples" :key="example" class="truncate font-mono text-xs text-muted">{{ example }}</p>
    </li>
  </ul>
</template>
