<script setup lang="ts">
import { computed, onMounted, reactive, ref } from 'vue'
import { useI18n } from 'vue-i18n'

import { api, responseError } from '@/api/client'
import type { CaptchaConfig, SolverKind, TestCaptchaSolver, UpdateCaptchaConfig } from '@/api/types'
import SecretField from '@/components/SecretField.vue'
import SectionHeader from '@/components/SectionHeader.vue'
import { useFetchState } from '@/composables/useFetchState'
import NumberWithUnit from '@/components/NumberWithUnit.vue'
import { sameServer } from '@/utils/credentialAddress'
import { WHOLE, isNumber } from '@/utils/numberInput'

const emit = defineEmits<{ error: [string] }>()
const { t } = useI18n()

/** The endpoint the API falls back to when none is stored. */
const DEFAULT_ENDPOINT = 'https://api.2captcha.com'
/** Matches the range the API clamps to, so a typed value is never silently changed. */
const MIN_TIMEOUT = 15
const MAX_TIMEOUT = 600

const form = reactive<CaptchaConfig>({
  solver: 'none',
  endpoint: '',
  has_api_key: false,
  manual_enabled: true,
  manual_timeout_seconds: 180,
  allow_plain_http: false
})
const apiKey = ref('')
const clearApiKey = ref(false)
const pending = ref(false)
const testing = ref(false)
const testResult = ref<{ ok: boolean, message: string } | null>(null)
const { loading, loadError, load } = useFetchState()
let loadRequest: Promise<boolean> | null = null
/** The editable fields as last loaded or saved, so the page can tell a leave what it would lose (RD-180-16). */
const editable = (): string => JSON.stringify([form.solver, form.endpoint, form.manual_enabled, form.manual_timeout_seconds, form.allow_plain_http])
const saved = ref(editable())
/** The endpoint as stored: the stored key belongs to its server (RD-1650-08). */
const storedEndpoint = ref('')
const dirty = computed(() => editable() !== saved.value || apiKey.value !== '' || clearApiKey.value)

const solverItems = computed(() => [
  { label: t('captcha.settings.solver.none'), value: 'none' satisfies SolverKind },
  { label: t('captcha.settings.solver.two_captcha'), value: 'two_captcha_compatible' satisfies SolverKind }
])
const solverActive = computed(() => form.solver !== 'none')
/** An empty endpoint keeps the stored one, so only a typed one can name another server. */
const keyMoved = computed(() => form.has_api_key && !clearApiKey.value
  && form.endpoint.trim() !== '' && !sameServer(storedEndpoint.value, form.endpoint))
const keyDescription = computed(() => {
  if (keyMoved.value) return t('common.forms.credential_address_changed')
  return form.has_api_key ? t('captcha.settings.api_key.stored') : t('captcha.settings.api_key.description')
})
/** Testing needs a key: the typed one, or one already stored for the same server. */
const canTest = computed(() => solverActive.value && (apiKey.value.trim().length > 0 || (form.has_api_key && !keyMoved.value)))

onMounted(() => { loadRequest = load(fetchConfig).then(() => loadError.value === null) })

/** The stored configuration into the form; a failure is the page's to show. */
async function fetchConfig(): Promise<string | null> {
  const response = await api.GET('/api/v1/captcha-config')
  if (!response.data) {
    const failure = responseError(response)
    emit('error', failure)
    return failure
  }
  apply(response.data)
  return null
}

function apply(config: CaptchaConfig): void {
  Object.assign(form, config)
  saved.value = editable()
  storedEndpoint.value = config.endpoint
  apiKey.value = ''
  clearApiKey.value = false
  testResult.value = null
}

/**
 * Asks the service what the key is worth. The key travels in the request body only, and a
 * key typed but not yet saved is tested as-is so a wrong one never has to be stored first.
 */
async function test(): Promise<void> {
  testing.value = true
  testResult.value = null
  const endpoint = form.endpoint.trim()
  const body: TestCaptchaSolver = {
    // The form's switch, saved or not, is the rule the typed endpoint is tried under (RD-1420-01).
    allow_plain_http: form.allow_plain_http,
    ...(endpoint ? { endpoint } : {}),
    ...(apiKey.value ? { api_key: apiKey.value } : {})
  }
  const response = await api.POST('/api/v1/captcha-config/test', { body })
  testing.value = false
  testResult.value = response.data
    ? { ok: true, message: t('captcha.settings.test.balance', { balance: response.data.balance }) }
    : { ok: false, message: responseError(response) }
}

async function save(): Promise<boolean> {
  if (loadRequest && !await loadRequest) return false
  // An emptied timeout would leave the key out of the PUT; the save waits for a number (RD-1110-10).
  if (!isNumber(form.manual_timeout_seconds)) {
    emit('error', t('settings.messages.number_empty'))
    return false
  }
  pending.value = true
  const endpoint = form.endpoint.trim()
  const body: UpdateCaptchaConfig = {
    solver: form.solver,
    manual_enabled: form.manual_enabled,
    manual_timeout_seconds: form.manual_timeout_seconds,
    allow_plain_http: form.allow_plain_http,
    // An empty field means "keep whatever is stored" rather than an invalid endpoint.
    ...(endpoint ? { endpoint } : {}),
    ...(apiKey.value ? { api_key: apiKey.value } : {}),
    ...(clearApiKey.value ? { clear_api_key: true } : {})
  }
  const response = await api.PUT('/api/v1/captcha-config', { body })
  pending.value = false
  if (!response.data) {
    emit('error', responseError(response))
    return false
  }
  apply(response.data)
  return true
}

defineExpose({ save, dirty })
</script>

<template>
  <UCard as="section" data-settings-anchor="captcha.settings" id="captcha-settings">
    <div class="mb-4 flex items-start justify-between gap-4">
      <div>
        <SectionHeader
          :eyebrow="t('captcha.settings.eyebrow')"
          :title="t('captcha.settings.title')"
          :description="t('captcha.settings.description')"
          level="sub"
        />
      </div>
      <UBadge :color="solverActive ? 'success' : 'neutral'" variant="subtle">
        {{ solverActive ? t('captcha.settings.state.active') : t('captcha.settings.state.off') }}
      </UBadge>
    </div>

    <div class="grid gap-3">
      <UFormField data-settings-anchor="captcha.solver" :label="t('captcha.settings.solver.label')" :description="t('captcha.settings.solver.description')">
        <USelect v-model="form.solver" :items="solverItems" value-key="value" :disabled="loading" class="w-full" />
      </UFormField>
      <UFormField :label="t('captcha.settings.endpoint.label')" :description="t('captcha.settings.endpoint.description')">
        <UInput
          v-model="form.endpoint"
          :placeholder="DEFAULT_ENDPOINT"
          :disabled="loading || !solverActive"
          class="w-full font-mono"
        />
      </UFormField>
      <UFormField
        data-settings-anchor="captcha.plain_http"
        :label="t('captcha.settings.plain_http.label')"
        :description="t('captcha.settings.plain_http.description')"
        orientation="horizontal"
      >
        <USwitch v-model="form.allow_plain_http" :disabled="loading || !solverActive" />
      </UFormField>
      <USwitch v-if="form.has_api_key" v-model="clearApiKey" size="sm" :label="t('captcha.settings.api_key.clear')" />
      <UFormField
        data-settings-anchor="captcha.api_key"
        :label="t('captcha.settings.api_key.label')"
        :description="keyDescription"
        :required="keyMoved"
      >
        <SecretField
          v-model="apiKey"
          purpose="foreign"
          maxlength="512"
          placeholder="••••••••"
          :disabled="loading || !solverActive || clearApiKey"
          class="w-full font-mono"
        />
      </UFormField>
    </div>

    <USeparator class="my-4" />
    <div class="grid gap-3">
      <UFormField :label="t('captcha.settings.manual.label')" :description="t('captcha.settings.manual.description')" orientation="horizontal">
        <USwitch v-model="form.manual_enabled" :disabled="loading" />
      </UFormField>
      <UFormField data-settings-anchor="captcha.timeout" :label="t('captcha.settings.timeout.label')" :description="t('captcha.settings.timeout.description')">
        <NumberWithUnit
          v-model="form.manual_timeout_seconds"
          unit="s"
          required
          :min="MIN_TIMEOUT"
          :max="MAX_TIMEOUT"
          :format-options="WHOLE"
          :disabled="loading || !form.manual_enabled"
          class="w-full"
        />
      </UFormField>
    </div>

    <UAlert
      v-if="testResult"
      class="mt-4"
      :color="testResult.ok ? 'success' : 'error'"
      :icon="testResult.ok ? 'i-lucide-circle-check' : 'i-lucide-circle-alert'"
      :title="testResult.message"
    />

    <p class="mt-4 text-xs leading-5 text-muted">{{ t('captcha.settings.hint') }}</p>
    <div class="mt-3 flex gap-2">
      <UButton
        type="button"
        icon="i-lucide-plug-zap"
        color="neutral"
        variant="outline"
        :label="t('captcha.settings.test.button')"
        :loading="testing"
        :disabled="loading || pending || !canTest"
        @click="test"
      />
    </div>
  </UCard>
</template>
