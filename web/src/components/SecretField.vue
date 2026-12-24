<script setup lang="ts">
/**
 * The one field for a password, a token, a passphrase or another secret (RD-1640-03).
 *
 * `purpose` has no default, because a browser and a password manager fill a password field by
 * what it says of itself, and one that says nothing is filled with the sign-in password:
 *
 * - `sign-in`: the rDownloader sign-in password as it is now, at the sign-in and wherever a
 *   change asks for it again. The password manager fills it.
 * - `new-sign-in`: the sign-in password being chosen, at the setup and at a change. The password
 *   manager offers a new one and stores it.
 * - `foreign`: every other secret, such as a hoster's password, an API key, a passphrase or a
 *   cookie. It is never the sign-in password, so nothing fills it: `new-password`, because `off`
 *   is not honoured on password fields, and the marks with which the password managers that
 *   read their own attribute leave a field alone.
 *
 * A browser still offers to store what was typed. rDownloader's sign-in has no user name, so a value
 * without one replaces the stored sign-in password; a `foreign` field therefore carries a user name
 * of its own in a hidden field before it, and is stored beside the sign-in (RD-1650-01). The
 * sign-in keeps none: a name there protects it in neither Firefox nor Chromium, and an entry stored
 * without one would no longer be filled.
 *
 * `multiline` is for a secret of several lines (cookies, a private key): a text area, readable,
 * with the same marks. A value that is meant to be seen, the archive password, is not a secret
 * field but a plain `UInput`. Everything else a caller writes reaches the inner control; `type`
 * and `autocomplete` are this component's. `secretFields.test.ts` holds all of it.
 */
import { computed } from 'vue'
import { useI18n } from 'vue-i18n'

defineOptions({ inheritAttrs: false })

const props = defineProps<{
  purpose: 'sign-in' | 'new-sign-in' | 'foreign'
  multiline?: boolean
  modelValue?: string | null | undefined
}>()
const emit = defineEmits<{ 'update:modelValue': [value: string] }>()

function typed(value: unknown): void {
  emit('update:modelValue', String(value ?? ''))
}

const { t } = useI18n()

/** With these a password manager that reads its own attribute leaves a field alone. */
const IGNORED = { 'data-1p-ignore': 'true', 'data-bwignore': 'true', 'data-form-type': 'other', 'data-lpignore': 'true' }

const marks = computed<Record<string, string>>(() => {
  if (props.purpose === 'sign-in') return { autocomplete: 'current-password' }
  if (props.purpose === 'new-sign-in') return { autocomplete: 'new-password' }
  return { autocomplete: 'new-password', ...IGNORED }
})
</script>

<template>
  <UTextarea v-if="props.multiline" v-bind="{ ...$attrs, ...marks }" :model-value="props.modelValue ?? ''" @update:model-value="typed" />
  <template v-else>
    <input v-if="props.purpose === 'foreign'" type="text" autocomplete="username" :value="t('common.forms.other_secret')" readonly hidden v-bind="IGNORED" />
    <UInput v-bind="{ ...$attrs, ...marks }" :model-value="props.modelValue ?? ''" type="password" @update:model-value="typed" />
  </template>
</template>
