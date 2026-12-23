<script setup lang="ts">
import { computed, ref } from 'vue'
import { useI18n } from 'vue-i18n'

import SecretField from '@/components/SecretField.vue'
import { useSessionStore } from '@/stores/session'

const emit = defineEmits<{ done: [] }>()
const { t } = useI18n()
const session = useSessionStore()

const password = ref('')
const confirmation = ref('')

const mismatch = computed(() => confirmation.value.length > 0 && confirmation.value !== password.value)
const canSubmit = computed(() => password.value.length >= 10 && confirmation.value === password.value)

async function submit(): Promise<void> {
  if (!canSubmit.value) return
  if (await session.submitPassword(password.value)) emit('done')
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
      />
    </UFormField>
    <UFormField :label="t('auth.confirm_password')" :error="mismatch ? t('auth.mismatch') : undefined" required>
      <SecretField
        v-model="confirmation"
        purpose="new-sign-in"
        icon="i-lucide-shield-check"
        size="lg"
        class="w-full"
      />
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
