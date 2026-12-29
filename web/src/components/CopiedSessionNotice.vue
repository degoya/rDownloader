<script setup lang="ts">
/**
 * After the service ended a sign-in whose old cookie came back (RD-1750-05): when it was and where
 * to look, on every page and in every browser until somebody closes it.
 */
import { computed } from 'vue'
import { useI18n } from 'vue-i18n'

import { useSessionStore } from '@/stores/session'
import { formatMoment } from '@/utils/format'

const { t } = useI18n()
const session = useSessionStore()
const actions = computed(() => [
  { label: t('auth.copied.sessions'), to: '/settings/security?tab=sessions', color: 'warning' as const, variant: 'solid' as const },
  { label: t('auth.copied.tokens'), to: '/settings/clients?tab=api', color: 'warning' as const, variant: 'outline' as const }
])
</script>

<template>
  <UAlert
    v-if="session.copiedSessionAt"
    class="shrink-0 rounded-none"
    color="warning"
    variant="subtle"
    icon="i-lucide-shield-alert"
    :title="t('auth.copied.title')"
    :description="t('auth.copied.text', { time: formatMoment(session.copiedSessionAt) })"
    :actions="actions"
    close
    data-testid="copied-session-notice"
    @update:open="session.dismissCopied()"
  />
</template>
