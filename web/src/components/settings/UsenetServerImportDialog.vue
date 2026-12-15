<script setup lang="ts">
/**
 * Usenet servers taken over from SABnzbd or NZBGet (RD-1590-02).
 *
 * The person picks `sabnzbd.ini`, a SABnzbd backup or `nzbget.conf`; the service answers what
 * each server would become — never with a password — and the person ticks which to take over.
 * The takeover sends the same file again with the chosen keys, so nothing decoded waits between
 * the two steps. Afterwards each new server can be tested where it stands in the list.
 */
import { computed, ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'

import { api, responseError, resultMessage } from '@/api/client'
import type { UsenetServer } from '@/api/types'
import {
  importUsenetServers,
  previewUsenetImport,
  type UsenetImportCandidate,
  type UsenetImportPreview,
  type UsenetImportStatus
} from '@/api/usenetImport'
import FormFeedback from '@/components/FormFeedback.vue'
import { translateServerMessage } from '@/i18n/server'
import { formatBytes } from '@/utils/format'

const open = defineModel<boolean>('open', { required: true })
const emit = defineEmits<{ imported: [servers: UsenetServer[]] }>()

const { t } = useI18n()
const file = ref<File | null>(null)
const preview = ref<UsenetImportPreview | null>(null)
const chosen = ref<string[]>([])
const testAfter = ref(true)
const pending = ref(false)
const error = ref<string | null>(null)
/** What the takeover did: the new servers with their test result, and what it left out. */
const created = ref<{ server: UsenetServer, test: 'running' | 'ok' | 'failed' | null, message: string | null }[]>([])
const refused = ref<{ name: string, reason: string }[]>([])
const done = ref(false)

const servers = computed(() => preview.value?.servers ?? [])

watch(open, value => { if (!value) reset() })

function reset(): void {
  file.value = null
  preview.value = null
  chosen.value = []
  error.value = null
  created.value = []
  refused.value = []
  done.value = false
}

function reason(code: string): string {
  return translateServerMessage({ code, message: code })
}

function statusColor(status: UsenetImportStatus): 'success' | 'neutral' | 'warning' | 'error' {
  switch (status) {
    case 'ready': return 'success'
    case 'exists': return 'neutral'
    case 'incomplete': return 'warning'
    default: return 'error'
  }
}

/** A refused or host-less server cannot be ticked; one that is here already can, on purpose. */
function selectable(server: UsenetImportCandidate): boolean {
  return server.status === 'ready' || server.status === 'exists'
}

function toggle(key: string, checked: boolean | 'indeterminate'): void {
  chosen.value = checked === true
    ? [...new Set([...chosen.value, key])]
    : chosen.value.filter(entry => entry !== key)
}

async function pick(picked: File | File[] | null | undefined): Promise<void> {
  const next = Array.isArray(picked) ? picked[0] : picked
  if (!next) return
  reset()
  file.value = next
  pending.value = true
  const answer = await previewUsenetImport(next)
  pending.value = false
  if (!answer.ok) {
    error.value = translateServerMessage(answer.message)
    return
  }
  preview.value = answer.data
  chosen.value = answer.data.servers.filter(server => server.selected).map(server => server.key)
}

async function takeOver(): Promise<void> {
  if (!file.value || !chosen.value.length) return
  pending.value = true
  error.value = null
  const answer = await importUsenetServers(file.value, chosen.value)
  pending.value = false
  if (!answer.ok) {
    error.value = translateServerMessage(answer.message)
    return
  }
  const names = new Map(servers.value.map(server => [server.key, server.name]))
  created.value = answer.data.created.map(server => ({ server, test: null, message: null }))
  refused.value = answer.data.refused.map(entry => ({ name: names.get(entry.key) ?? entry.key, reason: reason(entry.code) }))
  done.value = true
  // The file is not needed any more; the next import picks it again.
  file.value = null
  emit('imported', answer.data.created)
  if (testAfter.value) await Promise.all(created.value.map((_, index) => testCreated(index)))
}

async function testCreated(index: number): Promise<void> {
  const entry = created.value[index]
  if (!entry || !entry.server.enabled) return
  entry.test = 'running'
  const response = await api.POST('/api/v1/usenet/servers/{id}/test', { params: { path: { id: entry.server.id } } })
  entry.test = response.data ? 'ok' : 'failed'
  entry.message = response.data ? resultMessage(response.data) : responseError(response)
}

function hintText(server: UsenetImportCandidate): string[] {
  const lines = server.hints.map(reason)
  if (server.ignored.length) lines.push(t('usenet.import.ignored', { fields: server.ignored.join(', ') }))
  return lines
}

function refusalOf(server: UsenetImportCandidate): string | null {
  return server.reason ? reason(server.reason) : null
}
</script>

<template>
  <UModal v-model:open="open" :title="t('usenet.import.title')" :description="t('usenet.import.description')" :ui="{ content: 'max-w-3xl' }">
    <template #body>
      <div class="space-y-4" data-testid="usenet-import">
        <div class="flex flex-wrap items-center gap-3">
          <UFileUpload
            v-slot="{ open: choose }"
            :model-value="null"
            accept=".ini,.conf,.zip"
            reset
            :dropzone="false"
            data-testid="usenet-import-file"
            @update:model-value="pick"
          >
            <UButton icon="i-lucide-file-search" color="neutral" variant="outline" :label="t('usenet.import.pick')" :loading="pending && !preview" @click="choose()" />
          </UFileUpload>
          <span v-if="preview && file" class="truncate text-sm text-muted">{{ t('usenet.import.from', { file: file.name }) }}</span>
        </div>
        <FormFeedback :error="error" />

        <template v-if="preview && !done">
          <p class="text-sm text-toned">{{ t('usenet.import.found', { count: servers.length }, servers.length) }}</p>
          <ul v-if="servers.length" class="divide-y divide-muted border border-muted" data-testid="usenet-import-preview">
            <li v-for="server in servers" :key="server.key" class="flex flex-wrap items-start gap-3 p-3" data-import-row>
              <UCheckbox
                :model-value="chosen.includes(server.key)"
                :disabled="!selectable(server)"
                :aria-label="t('usenet.import.select', { name: server.name })"
                @update:model-value="(checked: boolean | 'indeterminate') => toggle(server.key, checked)"
              />
              <div class="min-w-0 flex-1">
                <p class="text-sm font-medium text-highlighted">{{ server.name }}</p>
                <p class="truncate font-mono text-xs text-muted">{{ server.host || '—' }}:{{ server.port }}<span v-if="server.username"> · {{ server.username }}</span><span v-if="server.has_password"> · {{ t('usenet.import.with_password') }}</span></p>
                <p class="mt-1 text-xs text-muted">
                  {{ t('usenet.summary.connections', { count: server.max_connections }, server.max_connections) }} · {{ t('usenet.import.rank', { rank: server.priority + 1 }) }}<span v-if="server.quota_bytes"> · {{ t('usenet.import.quota', { size: formatBytes(String(server.quota_bytes)) }) }}</span>
                </p>
                <p v-if="refusalOf(server)" class="mt-1 text-xs text-error">{{ refusalOf(server) }}</p>
                <p v-for="line in hintText(server)" :key="line" class="mt-1 text-xs text-warning">{{ line }}</p>
              </div>
              <UBadge size="sm" color="neutral" variant="outline">{{ server.tls ? 'TLS' : 'PLAIN' }}</UBadge>
              <UBadge v-if="!server.enabled" size="sm" color="neutral" variant="subtle">{{ t('usenet.chain.disabled') }}</UBadge>
              <UBadge size="sm" :color="statusColor(server.status)" variant="subtle">{{ t(`usenet.import.status.${server.status}`) }}</UBadge>
            </li>
          </ul>
          <USwitch v-model="testAfter" size="sm" :label="t('usenet.import.test_after')" />
        </template>

        <template v-if="done">
          <p class="text-sm text-toned" data-testid="usenet-import-done">{{ t('usenet.import.done', { count: created.length }, created.length) }}</p>
          <ul v-if="created.length" class="divide-y divide-muted border border-muted">
            <li v-for="(entry, index) in created" :key="entry.server.id" class="flex flex-wrap items-center gap-3 p-3">
              <span class="min-w-0 flex-1 truncate text-sm">{{ entry.server.name }}</span>
              <span v-if="entry.test === 'running'" class="text-xs text-muted">{{ t('usenet.import.testing') }}</span>
              <span v-else-if="entry.test === 'ok'" class="text-xs text-success">{{ t('usenet.import.test_ok') }}</span>
              <span v-else-if="entry.test === 'failed'" class="text-xs text-error">{{ entry.message }}</span>
              <UButton v-if="entry.server.enabled && entry.test !== 'running'" size="xs" color="neutral" variant="ghost" icon="i-lucide-plug-zap" :label="t('common.actions.test')" @click="testCreated(index)" />
            </li>
          </ul>
          <p v-for="entry in refused" :key="entry.name" class="text-xs text-error">{{ t('usenet.import.not_created', { name: entry.name, reason: entry.reason }) }}</p>
        </template>
      </div>
    </template>
    <template #footer>
      <UButton color="neutral" variant="outline" :label="t('usenet.import.close')" @click="open = false" />
      <UButton
        v-if="preview && !done"
        color="primary"
        icon="i-lucide-server-cog"
        :label="t('usenet.import.confirm')"
        :disabled="!chosen.length"
        :loading="pending"
        data-testid="usenet-import-confirm"
        @click="takeOver"
      />
    </template>
  </UModal>
</template>
