<script setup lang="ts">
/**
 * Whether a subscription's entries may point into the person's own network (RD-1660-04).
 *
 * A stored subscription has an answer, so it is a switch. A new one has none until it is saved:
 * the service decides by the address, and the form says so instead of showing a switch in a
 * position nobody has checked.
 */
import { computed } from 'vue'
import { useI18n } from 'vue-i18n'

import type { SubscriptionFormFields } from '@/utils/subscriptionForm'

const props = defineProps<{ editing: boolean, script: boolean }>()
const reach = defineModel<SubscriptionFormFields['reach']>({ required: true })

const { t } = useI18n()

const allowed = computed({
  get: () => reach.value === 'on',
  set: value => { reach.value = value ? 'on' : 'off' }
})

const choices = computed(() => [
  { value: 'auto', label: t('subscriptions.form.reach_choices.auto') },
  { value: 'on', label: t('subscriptions.form.reach_choices.on') },
  { value: 'off', label: t('subscriptions.form.reach_choices.off') }
])

/** What the choice does, and for a new subscription what the service will store. */
const description = computed(() => {
  if (reach.value !== 'auto') return t('subscriptions.form.reach_description')
  const decided = props.script ? t('subscriptions.form.reach_script_description') : t('subscriptions.form.reach_auto_description')
  return `${t('subscriptions.form.reach_description')} ${decided}`
})
</script>

<template>
  <UFormField :label="t('subscriptions.form.reach')" :description="description">
    <USwitch v-if="editing" v-model="allowed" data-testid="subscription-reach" />
    <USelect
      v-else
      v-model="reach"
      class="w-full"
      :items="choices"
      value-key="value"
      data-testid="subscription-reach"
    />
  </UFormField>
</template>
