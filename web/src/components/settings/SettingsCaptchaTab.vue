<script setup lang="ts">
/**
 * Captcha & solver: the card that used to sit under Network (RD-110-29). Its configuration is a
 * separate, redacted API document, saved by the page-level save button through `saveCaptcha`,
 * the way the network page used to forward it.
 */
import { computed, ref } from 'vue'

import SettingsCaptchaCard from '@/components/SettingsCaptchaCard.vue'
import SettingsPage from '@/components/settings/SettingsPage.vue'

const emit = defineEmits<{ error: [string] }>()
const captchaCard = ref<InstanceType<typeof SettingsCaptchaCard> | null>(null)

async function saveCaptcha(): Promise<boolean> {
  return await captchaCard.value?.save() ?? true
}

/** The card holds its own form, which the page loses when it leaves this section (RD-180-16). */
const dirty = computed(() => captchaCard.value?.dirty ?? false)

defineExpose({ saveCaptcha, dirty })
</script>

<template>
  <SettingsPage section="captcha">
    <SettingsCaptchaCard ref="captchaCard" @error="(text: string) => emit('error', text)" />
  </SettingsPage>
</template>
