<script setup lang="ts">
import { computed, ref } from 'vue'
import { useI18n } from 'vue-i18n'

import SecretField from '@/components/SecretField.vue'
import TimezoneSelect from '@/components/TimezoneSelect.vue'
import { defaultSettings } from '@/settingsDefaults'
import { useSessionStore } from '@/stores/session'
import { detectedTimezone } from '@/utils/timezones'

const emit = defineEmits<{ done: [] }>()
const { t } = useI18n()
const session = useSessionStore()

const password = ref('')
const confirmation = ref('')
// Where the person sits is the best guess at the zone their schedules mean (RD-1650-19).
const timezone = ref(detectedTimezone() ?? defaultSettings().bandwidth_timezone)

const mismatch = computed(() => confirmation.value.length > 0 && confirmation.value !== password.value)
const canSubmit = computed(() => password.value.length >= 10 && confirmation.value === password.value)

async function submit(): Promise<void> {
  if (!canSubmit.value) return
  if (await session.submitPassword(password.value, undefined, timezone.value)) emit('done')
}
</script>

<template>
  <!-- Setup already ran: the backend rejects a second /auth/setup, so only report the state. -->
  <UAlert
    v-if="!session.setupRequired"
    color="success"
    icon="i-lucide-shield-check"
    :title="t('wizard.password.configured')"
    :description="t('wizard.password.configured_hint')"
  />

  <form v-else class="max-w-md space-y-4" @submit.prevent="submit">
    <UFormField :label="t('auth.password')" :hint="t('wizard.password.rule')" required>
      <SecretField
        v-model="password"
        purpose="new-sign-in"
        icon="i-lucide-key-round"
        size="lg"
        autofocus
        class="w-full"
        data-testid="wizard-password"
      />
    </UFormField>
    <UFormField :label="t('auth.confirm_password')" :error="mismatch ? t('auth.mismatch') : undefined" required>
      <SecretField
        v-model="confirmation"
        purpose="new-sign-in"
        icon="i-lucide-shield-check"
        size="lg"
        class="w-full"
        data-testid="wizard-password-confirm"
      />
    </UFormField>
    <UFormField :label="t('wizard.password.timezone')" :description="t('wizard.password.timezone_hint')">
      <TimezoneSelect v-model="timezone" :aria-label="t('wizard.password.timezone')" data-testid="wizard-timezone" />
    </UFormField>
    <UAlert v-if="session.error" color="error" role="alert" icon="i-lucide-circle-alert" :description="session.error" />
    <UButton
      type="submit"
      size="lg"
      icon="i-lucide-arrow-right"
      trailing
      :label="t('wizard.password.submit')"
      :loading="session.pending"
      :disabled="!canSubmit"
    />
  </form>
</template>
