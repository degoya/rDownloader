<script setup lang="ts">
/** The choice to stay signed in, never ticked beforehand (RD-1750-05, owner, 2026-12-29). */
import { useI18n } from 'vue-i18n'

const stay = defineModel<boolean>({ required: true })
const { t } = useI18n()
</script>

<template>
  <UCheckbox v-model="stay" :label="t('auth.stay')" :description="t('auth.stay_hint')" data-testid="stay-signed-in" />
</template>
