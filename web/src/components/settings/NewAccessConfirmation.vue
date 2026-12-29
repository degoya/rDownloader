<script setup lang="ts">
/**
 * The proof the service asks for before a session hands out an access that outlives it: an API
 * token, more areas for one, a paired device (RD-1750-06). Somebody who signed in without the
 * password may sign in once more instead. Nothing is shown while no session is in play, because
 * the sign-in is switched off for this computer.
 */
import { computed, ref } from 'vue'
import { useI18n } from 'vue-i18n'

import SecretField from '@/components/SecretField.vue'
import { useSessionStore } from '@/stores/session'
import { currentPage } from '@/utils/identityProvider'

/** The sentences under the field, where the change is none of those above. */
const props = defineProps<{ hint?: string, hintFresh?: string }>()
const password = defineModel<string>({ required: true })
const { t } = useI18n()
const session = useSessionStore()
const again = ref(false)
const withPasskey = computed(() => session.signedInWith === 'passkey' && session.passkeyOffered)
const withProvider = computed(() => session.signedInWith === 'provider' && session.providerName !== null)
const other = computed(() => withPasskey.value || withProvider.value)

async function passkey(): Promise<void> {
  again.value = await session.submitPasskey(session.staysSignedIn)
}
</script>

<template>
  <div v-if="session.confirmsNewAccess" class="space-y-2" data-testid="new-access-confirmation">
    <UFormField :label="t('system.new_access.password')" :description="other ? props.hintFresh ?? t('system.new_access.hint_fresh') : props.hint ?? t('system.new_access.hint')" :required="!other">
      <SecretField v-model="password" purpose="sign-in" icon="i-lucide-key-round" :required="!other" class="w-full" />
    </UFormField>
    <UButton v-if="withPasskey" color="neutral" variant="subtle" icon="i-lucide-key-round" :label="t('system.new_access.passkey')" :loading="session.pending" @click="passkey" />
    <UButton
      v-if="withProvider"
      color="neutral"
      variant="subtle"
      icon="i-lucide-shield-check"
      :label="t('system.new_access.provider', { name: session.providerName })"
      :loading="session.pending"
      @click="session.signInWithProvider(currentPage(), session.staysSignedIn)"
    />
    <p v-if="again" class="text-xs text-success" role="status">{{ t('system.new_access.done') }}</p>
    <UAlert v-else-if="session.error" color="error" role="alert" :description="session.error" />
  </div>
</template>
