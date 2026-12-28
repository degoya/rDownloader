<script setup lang="ts">
/**
 * The assistant's second way: a full backup instead of the steps (RD-1720-06). Choose it, see what
 * it holds, say where its storage locations lie here, restore, wait for the restart. Nothing here
 * changes before "Restore now", and going back ends the attempt with what was uploaded.
 */
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'

import { NETWORK_UNREACHABLE } from '@/api/client'
import type { RestoreMapping } from '@/api/fullRestore'
import {
  closeSetupRestore,
  openSetupRestore,
  previewSetupRestore,
  setupRestoreOutcome,
  startSetupRestore,
  uploadSetupArchive,
  type SetupAttempt
} from '@/api/setupRestore'
import type { RestorePreview, RestoreProblem } from '@/api/types'
import RestoreContents from '@/components/restore/RestoreContents.vue'
import RestoreProblems from '@/components/restore/RestoreProblems.vue'
import SecretField from '@/components/SecretField.vue'
import { useSessionStore } from '@/stores/session'
import { formatBytes } from '@/utils/format'
import { suggestedFolder } from '@/utils/suggestedFolder'

const emit = defineEmits<{ back: [], done: [] }>()
const { t } = useI18n()
const session = useSessionStore()

const POLL_MS = 2000
/** From when on the page says that the restart takes long. */
const SLOW_MS = 180_000
/** Answers to the start that do not say what became of it. */
const UNDECIDED: (string | null)[] = [null, NETWORK_UNREACHABLE, 'auth.setup_restoring', 'backup.restore_busy']

type Stage = 'source' | 'contents' | 'running' | 'done'
const stage = ref<Stage>(session.setupRestoring ? 'running' : 'source')
const running = ref<'elsewhere' | 'checking' | 'restarting' | 'manual'>('elsewhere')
const slow = ref(false)

const kind = ref<'upload' | 'path'>('upload')
const file = ref<File | null>(null)
const path = ref('')
const passphrase = ref('')
const isBundle = ref(false)
const kindItems = computed(() => [
  { label: t('wizard.restore.source.upload'), value: 'upload' },
  { label: t('wizard.restore.source.path'), value: 'path' }
])

let attempt: SetupAttempt | null = null
/** The attempt holds the whole of the chosen file already: another passphrase sends nothing again. */
let uploaded = false
const share = ref<number | null>(null)
const busy = ref(false)
const error = ref<string | null>(null)

const preview = ref<RestorePreview | null>(null)
const targets = ref<Record<string, string>>({})
const problems = ref<RestoreProblem[]>([])
const refused = ref(false)
/** The backup has no sign-in password: the service asked for one, and only then the fields are there. */
const needsPassword = ref(false)
const newPassword = ref('')
const confirmation = ref('')
const heading = ref<HTMLElement | null>(null)

const missingRoots = computed(() => (preview.value?.storage_roots ?? []).filter(root => !root.exists_here))
const canRead = computed(() => !busy.value && passphrase.value.length > 0
  && (kind.value === 'path' ? path.value.trim() !== '' : file.value !== null && !isBundle.value))
const canStart = computed(() => !busy.value && !preview.value?.from_newer_version
  && missingRoots.value.every(root => root.not_checked || (targets.value[root.id] ?? '').trim() !== '')
  && (!needsPassword.value || (newPassword.value.length >= 10 && confirmation.value === newPassword.value)))
const mismatch = computed(() => confirmation.value.length > 0 && confirmation.value !== newPassword.value)

/** Why the start's answer never came; shown when nothing came of it. */
let lostAnswer: string | null = null
let timer: ReturnType<typeof setTimeout> | undefined
let gone = false

onMounted(() => {
  if (stage.value === 'running') follow(Date.now())
})
onBeforeUnmount(() => {
  gone = true
  clearTimeout(timer)
  dropAttempt()
})
// Whoever reads with a screen reader hears where they are.
watch(stage, () => void nextTick(() => heading.value?.focus()))
watch(kind, () => {
  error.value = null
})

function dropAttempt(): void {
  if (attempt && stage.value !== 'running' && stage.value !== 'done') void closeSetupRestore(attempt)
  attempt = null
  uploaded = false
}

async function choose(chosen: File | null | undefined): Promise<void> {
  if (!chosen) return
  dropAttempt()
  error.value = null
  file.value = chosen
  // A settings bundle is JSON; an archive never begins with a brace.
  isBundle.value = (await chosen.slice(0, 1).text()) === '{'
}

/** Shows a failure; an attempt that is over is opened anew by the next try. */
function fail(answer: { error: string, code: string | null }): void {
  error.value = answer.error
  if (answer.code === 'backup.setup_attempt_over') dropAttempt()
}

async function read(): Promise<void> {
  if (!canRead.value) return
  error.value = null
  busy.value = true
  try {
    const upload = kind.value === 'upload' ? file.value : null
    if (!attempt || (upload !== null) !== uploaded) {
      dropAttempt()
      const opened = await openSetupRestore(upload?.size ?? null)
      if (!opened.ok) return fail(opened)
      attempt = opened.data
      if (gone) return dropAttempt()
      if (upload) {
        const sent = await uploadSetupArchive(attempt, upload, (value) => {
          share.value = Math.round(value * 100)
        })
        share.value = null
        if (!sent.ok) {
          dropAttempt()
          return fail(sent)
        }
        uploaded = true
      }
    }
    const answer = await previewSetupRestore(attempt, upload ? null : path.value.trim(), passphrase.value)
    if (!answer.ok) return fail(answer)
    preview.value = answer.data.preview
    needsPassword.value = false
    const suggested = answer.data.suggested_storage_path
    // Two locations never share a folder, and one that is here may already be the suggested one.
    const several = preview.value.storage_roots.length > 1
    targets.value = Object.fromEntries(missingRoots.value.map(root => [
      root.id,
      // On another computer it may well be there: it stays unless somebody names a folder here.
      root.not_checked ? '' : suggestedFolder(suggested, several ? root.name : null)
    ]))
    refused.value = false
    problems.value = []
    stage.value = 'contents'
  } finally {
    share.value = null
    busy.value = false
  }
}

function another(): void {
  dropAttempt()
  file.value = null
  preview.value = null
  error.value = null
  stage.value = 'source'
}

async function start(): Promise<void> {
  if (!canStart.value || !attempt) return
  error.value = null
  busy.value = true
  const mappings: RestoreMapping[] = missingRoots.value
    .map(root => ({ storage_root_id: root.id, path: (targets.value[root.id] ?? '').trim() }))
    .filter(mapping => mapping.path !== '')
  running.value = 'checking'
  stage.value = 'running'
  const answer = await startSetupRestore(attempt, passphrase.value, mappings, needsPassword.value ? newPassword.value : null)
  busy.value = false
  if (!answer.ok && UNDECIDED.includes(answer.code)) {
    // The connection or a proxy in between gave up; the service goes on by itself.
    lostAnswer = answer.error
    return follow(Date.now())
  }
  if (!answer.ok) {
    stage.value = answer.code === 'backup.setup_attempt_over' ? 'source' : 'contents'
    if (answer.code === 'backup.setup_password_needed') needsPassword.value = true
    return fail(answer)
  }
  problems.value = answer.data.report.problems
  if (answer.data.state === 'refused') {
    refused.value = true
    stage.value = 'contents'
    return
  }
  passphrase.value = newPassword.value = confirmation.value = ''
  running.value = answer.data.state === 'restarting' ? 'restarting' : 'manual'
  follow(Date.now())
}

function follow(since: number): void {
  timer = setTimeout(async () => {
    const outcome = await setupRestoreOutcome().catch(() => 'waiting' as const)
    if (gone) return
    if (outcome === 'waiting') {
      slow.value = running.value === 'restarting' && Date.now() - since > SLOW_MS
      return follow(since)
    }
    attempt = null
    uploaded = false
    if (outcome === 'rolled_back') {
      error.value = lostAnswer ?? (running.value === 'elsewhere' ? null : t('wizard.restore.rolled_back'))
      lostAnswer = null
      stage.value = 'source'
      return
    }
    stage.value = 'done'
  }, POLL_MS)
}
</script>

<template>
  <section aria-labelledby="wizard-restore-title">
    <h2 id="wizard-restore-title" ref="heading" tabindex="-1" class="mb-1 text-lg font-semibold text-highlighted outline-none">
      {{ stage === 'running' ? t('wizard.restore.running.title') : stage === 'done' ? t('wizard.restore.done.title') : t('wizard.start.restore.title') }}
    </h2>
    <UAlert v-if="error" class="my-4" color="error" role="alert" icon="i-lucide-circle-alert" :description="error" data-testid="wizard-restore-error" />

    <form v-if="stage === 'source'" class="max-w-2xl space-y-5" @submit.prevent="read">
      <p class="text-sm leading-6 text-muted">{{ t('wizard.restore.lead') }}</p>
      <UFormField :label="t('wizard.restore.source.title')">
        <URadioGroup v-model="kind" :items="kindItems" :disabled="busy" data-testid="wizard-restore-kind" />
      </UFormField>
      <div v-if="kind === 'upload'" class="flex flex-wrap items-center gap-3">
        <UFileUpload
          v-slot="{ open }"
          :model-value="null"
          accept=".rdbackup,.json"
          reset
          :dropzone="false"
          data-testid="wizard-restore-file"
          @update:model-value="choose"
        >
          <UButton
            icon="i-lucide-file-archive"
            color="neutral"
            variant="outline"
            :label="t('system.backup.full_restore.source.file_pick')"
            :disabled="busy"
            @click="open()"
          />
        </UFileUpload>
        <span v-if="file" class="min-w-0 break-all text-sm text-toned">
          {{ t('wizard.restore.source.chosen', { name: file.name, size: formatBytes(String(file.size)) }) }}
        </span>
      </div>
      <UFormField v-else :label="t('wizard.restore.source.path_label')" :description="t('wizard.restore.source.path_hint')" required>
        <UInput
          v-model="path"
          class="w-full font-mono"
          :placeholder="t('system.backup.full_restore.source.path_placeholder')"
          :disabled="busy"
          data-testid="wizard-restore-path"
        />
      </UFormField>
      <UAlert
        v-if="kind === 'upload' && isBundle"
        color="warning"
        role="alert"
        icon="i-lucide-file-json"
        :description="t('wizard.restore.source.bundle')"
        data-testid="wizard-restore-bundle"
      />
      <UFormField :label="t('system.backup.full_restore.passphrase.label')" :description="t('wizard.restore.passphrase.hint')" required>
        <SecretField v-model="passphrase" purpose="foreign" class="w-full" data-testid="wizard-restore-passphrase" />
      </UFormField>
      <p v-if="busy" class="text-sm text-toned" role="status">
        {{ share === null ? t('wizard.restore.reading') : t('wizard.restore.uploading', { percent: share }) }}
      </p>
      <div class="flex flex-wrap justify-between gap-3">
        <UButton color="neutral" variant="ghost" icon="i-lucide-arrow-left" :label="t('wizard.actions.back')" @click="emit('back')" />
        <UButton
          type="submit"
          icon="i-lucide-scan-search"
          :label="t('system.backup.full_restore.preview.action')"
          :disabled="!canRead"
          :loading="busy"
          data-testid="wizard-restore-read"
        />
      </div>
    </form>

    <form v-else-if="stage === 'contents' && preview" class="space-y-5" @submit.prevent="start">
      <template v-if="refused">
        <UAlert color="error" role="alert" icon="i-lucide-circle-x" :description="t('wizard.restore.refused')" />
        <RestoreProblems :problems="problems" />
      </template>
      <RestoreContents :preview="preview" />
      <div v-if="missingRoots.length" class="space-y-3" data-testid="wizard-restore-folders">
        <h3 class="text-sm font-semibold text-highlighted">{{ t('system.backup.full_restore.mapping.title') }}</h3>
        <p class="text-sm text-muted">{{ t('wizard.restore.folders.hint') }}</p>
        <UFormField
          v-for="root in missingRoots"
          :key="root.id"
          :label="t('wizard.restore.folders.target', { name: root.name })"
          :description="`${root.path} – ${t(root.not_checked ? 'wizard.restore.folders.not_checked' : 'wizard.restore.folders.missing')}`"
          :required="!root.not_checked"
        >
          <UInput v-model="targets[root.id]" class="w-full font-mono" />
        </UFormField>
      </div>
      <div v-if="needsPassword" class="max-w-md space-y-4" data-testid="wizard-restore-password">
        <UFormField :label="t('auth.password')" :hint="t('wizard.password.rule')" required>
          <SecretField v-model="newPassword" purpose="new-sign-in" autofocus class="w-full" data-testid="wizard-restore-new-password" />
        </UFormField>
        <UFormField :label="t('auth.confirm_password')" :error="mismatch ? t('auth.mismatch') : undefined" required>
          <SecretField v-model="confirmation" purpose="new-sign-in" class="w-full" data-testid="wizard-restore-confirm" />
        </UFormField>
      </div>
      <div class="flex flex-wrap justify-between gap-3">
        <UButton color="neutral" variant="ghost" icon="i-lucide-arrow-left" :label="t('wizard.restore.other')" @click="another" />
        <UButton
          type="submit"
          icon="i-lucide-archive-restore"
          :label="t('wizard.restore.start')"
          :disabled="!canStart"
          data-testid="wizard-restore-start"
        />
      </div>
    </form>

    <div v-else-if="stage === 'running'" class="space-y-4" role="status" data-testid="wizard-restore-running">
      <div class="flex items-start gap-3 text-toned">
        <UIcon name="i-lucide-loader-circle" class="mt-1 size-5 shrink-0 animate-spin text-primary" />
        <p class="text-sm leading-6">{{ t(`wizard.restore.running.${running}`) }}</p>
      </div>
      <p v-if="slow" class="text-sm text-warning">{{ t('wizard.restore.running.slow') }}</p>
    </div>

    <div v-else-if="stage === 'done'" class="space-y-4" data-testid="wizard-restore-done">
      <UAlert
        color="success"
        icon="i-lucide-circle-check"
        :description="t('wizard.restore.done.sign_in')"
      />
      <template v-if="problems.length">
        <p class="text-sm text-toned">{{ t('wizard.restore.done.open_items') }}</p>
        <RestoreProblems :problems="problems" />
      </template>
      <p v-else-if="running !== 'elsewhere'" class="text-sm text-toned">{{ t('wizard.restore.done.nothing') }}</p>
      <UButton
        icon="i-lucide-arrow-right"
        trailing
        :label="t('wizard.restore.done.continue')"
        data-testid="wizard-restore-continue"
        @click="emit('done')"
      />
    </div>
  </section>
</template>
