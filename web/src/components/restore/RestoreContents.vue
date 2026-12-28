<script setup lang="ts">
/**
 * What a full backup holds, as the preview read it: the restore dialog and the setup assistant
 * show the same (RD-1720-05, RD-1720-06). Plugins and accesses by name, never a value, and at the
 * end what no backup carries.
 */
import { computed } from 'vue'
import { useI18n } from 'vue-i18n'

import type { RestorePreview } from '@/api/types'
import { restoreProblemText } from '@/components/restore/restoreText'
import { formatBytes, formatMoment } from '@/utils/format'

const props = defineProps<{ preview: RestorePreview }>()
const { t } = useI18n()

/** The user's own scripts the archive brings: programs, so the preview says so by itself. */
const scripts = computed(() => props.preview.parts.find(part => part.kind === 'script')?.count ?? 0)
const plugins = computed(() => props.preview.plugins
  .map(plugin => plugin.enabled
    ? `${plugin.name} ${plugin.version}`
    : `${plugin.name} ${plugin.version} (${t('system.backup.full_restore.preview.plugin_off')})`)
  .join(', '))
const kindLabel = (kind: string) => t(`system.backup.full_restore.preview.kind.${kind}`)
</script>

<template>
  <div class="space-y-3">
    <p class="text-sm text-toned">
      {{ t('system.backup.full_restore.preview.created', { date: formatMoment(preview.created_at), version: preview.app_version, size: formatBytes(String(preview.archive_size)) }) }}
    </p>
    <UAlert v-if="preview.from_newer_version" color="warning" :description="t('system.backup.full_restore.preview.newer', { version: preview.current_version })" />
    <ul class="grid gap-1 text-sm text-toned sm:grid-cols-2">
      <li v-for="part in preview.parts" :key="part.kind">
        {{ t('common.text.labelled', { label: kindLabel(part.kind), value: t('system.backup.full_restore.preview.part', { count: part.count, size: formatBytes(String(part.size)) }) }) }}
      </li>
    </ul>
    <p class="text-sm text-toned">
      {{ t('system.backup.full_restore.preview.counts', { categories: preview.categories, accounts: preview.accounts, proxies: preview.proxy_profiles, servers: preview.usenet_servers, subscriptions: preview.subscriptions, hotfolders: preview.hotfolders }) }}
    </p>
    <p class="text-sm text-toned">
      {{ t('system.backup.full_restore.preview.state', { partial: preview.partial_transfers, trust: preview.plugin_trust_rows }) }}
      {{ preview.credentials_included ? t('system.backup.full_restore.preview.credentials_included') : t('system.backup.full_restore.preview.credentials_missing') }}
    </p>

    <div v-if="preview.plugins_included" class="text-sm" data-testid="full-restore-plugins">
      <p class="text-toned">
        {{ t('system.backup.full_restore.preview.plugins', { count: preview.plugins.length }, preview.plugins.length) }}.
        {{ t('system.backup.full_restore.preview.plugins_replace') }}
      </p>
      <p v-if="plugins" class="break-words text-xs text-muted">{{ plugins }}</p>
    </div>
    <p v-else class="text-sm text-warning" data-testid="full-restore-plugins">
      {{ t('system.backup.full_restore.preview.plugins_missing') }}
    </p>
    <div v-if="preview.trusted_keys.length" class="text-sm" data-testid="full-restore-keys">
      <p class="text-toned">{{ t('system.backup.full_restore.preview.trusted_keys') }}</p>
      <ul class="text-xs text-muted">
        <li v-for="key in preview.trusted_keys" :key="key.id" class="break-all">
          {{ t('common.text.labelled', { label: key.id, value: key.fingerprint }) }}
        </li>
      </ul>
    </div>
    <ul v-if="preview.accesses.length" class="space-y-1 text-sm text-toned" data-testid="full-restore-accesses">
      <li v-for="access in preview.accesses" :key="access.kind" class="break-words">
        {{ t('common.text.labelled', { label: t(`system.backup.full_restore.preview.access.${access.kind}`), value: access.names.join(', ') }) }}
      </li>
    </ul>

    <UAlert
      v-if="scripts > 0"
      color="warning"
      icon="i-lucide-file-terminal"
      :description="t('system.backup.full_restore.preview.scripts', { count: scripts }, scripts)"
      data-testid="full-restore-scripts"
    />
    <ul v-if="preview.left_out?.length" class="space-y-1 text-sm text-warning" data-testid="full-restore-left-out">
      <li v-for="left in preview.left_out" :key="left.code">{{ restoreProblemText(left) }}</li>
    </ul>

    <div class="border-s-2 border-muted ps-3 text-sm" data-testid="full-restore-not-included">
      <p class="font-medium text-highlighted">{{ t('system.backup.full_restore.preview.not_included.title') }}</p>
      <p class="text-toned">{{ t('system.backup.full_restore.preview.not_included.text') }}</p>
      <p v-if="preview.second_factor" class="text-warning">{{ t('system.backup.full_restore.preview.not_included.second_factor') }}</p>
    </div>
  </div>
</template>
