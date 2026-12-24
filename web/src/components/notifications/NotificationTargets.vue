<script setup lang="ts">
import { computed, onMounted, reactive, ref } from 'vue'
import { useI18n } from 'vue-i18n'

import { api, responseError } from '@/api/client'
import type { NotificationDestination, NotificationTarget, NotificationTargetRequest } from '@/api/types'
import DataState from '@/components/DataState.vue'
import FormActions from '@/components/FormActions.vue'
import FormListLayout from '@/components/FormListLayout.vue'
import SecretField from '@/components/SecretField.vue'
import SectionHeader from '@/components/SectionHeader.vue'
import { useCopyName } from '@/composables/useCopyName'
import { useEditableList } from '@/composables/useEditableList'
import { useDebouncedEventRefresh } from '@/composables/useDebouncedEventRefresh'
import { useFormFocus } from '@/composables/useFormFocus'
import { pluginCodeText } from '@/i18n/plugins'
import { PLAIN, orNull } from '@/utils/numberInput'
import { withPluginVersion } from '@/utils/pluginVersion'
import { sameNotificationAddress } from '@/utils/credentialAddress'
import { editingRowClass } from '@/utils/editingRow'
import FormFeedback from '@/components/FormFeedback.vue'
import SettingsCrossLink from '@/components/settings/SettingsCrossLink.vue'

const targets = defineModel<NotificationTarget[]>({ required: true })
const props = defineProps<{
  /** True while the tab's fetch is still running; the empty state waits for it (RD-104-07). */
  loading?: boolean | undefined
  /** The tab's fetch failure, so an unreachable service is not drawn as an empty list. */
  loadError?: string | null | undefined
}>()
const emit = defineEmits<{ changed: [] }>()
const { t } = useI18n()
const testing = ref<string | null>(null)
const message = ref<string | null>(null)
const formElement = ref<HTMLFormElement | null>(null)
const focusForm = useFormFocus(formElement)
const recipients = ref('')
const copyName = useCopyName()
const duplicatingId = ref<string | null>(null)
/** The copy whose original held a secret; its form says the secret has to be entered again. */
const secretMissingId = ref<string | null>(null)
/** Matches the name check in `crates/rd-api-admin/src/notify_handlers.rs`. */
const MAX_TARGET_NAME = 100

function emptyForm(): NotificationTargetRequest {
  return { name: '', kind: 'webhook', enabled: true, endpoint: '', config: {}, secret: null, clear_secret: false }
}

const form = reactive<NotificationTargetRequest>(emptyForm())

const list = useEditableList<NotificationTarget, NotificationTargetRequest>({
  list: targets,
  create: body => api.POST('/api/v1/notifications/targets', { body }),
  update: (id, body) => api.PUT('/api/v1/notifications/targets/{id}', { params: { path: { id } }, body }),
  destroy: id => api.DELETE('/api/v1/notifications/targets/{id}', { params: { path: { id } } }),
  reset: () => {
    recipients.value = ''
    secretMissingId.value = null
    Object.assign(form, emptyForm())
  },
  confirmDelete: target => ({
    title: t('notifications.target.delete_title'),
    description: t('notifications.target.delete_description', { name: target.name }),
    confirmLabel: t('common.actions.delete'),
    confirmIcon: 'i-lucide-trash-2',
    destructive: true
  })
})
const { editingId, pending, error } = list

/** Installed notification-destination plugins; empty unless at least one is installed. */
const destinations = ref<NotificationDestination[]>([])

async function loadDestinations(): Promise<void> {
  const response = await api.GET('/api/v1/notifications/destinations')
  if (response.data) destinations.value = response.data
}

onMounted(() => {
  void loadDestinations()
})

/**
 * What this list does when the bus says the installed plugins changed.
 *
 * The destinations come solely from installed notifier plugins, and they decide whether the
 * `plugin` kind is offered at all. Read once on mount, the form kept the kind hidden after a
 * notifier was installed elsewhere — the feature simply appeared not to exist — and kept
 * offering it after the last one was removed, which produces a target that fails on its first
 * delivery.
 *
 * The channel is `plugin_catalog.changed`, not `plugin.changed`: the list comes from
 * `/api/v1/notifications/destinations`, which costs `Config`, and an event is delivered only to
 * a subscriber holding that event's exact scope — `plugin.changed` is the same payload at
 * `Admin` and would never arrive here.
 *
 * Refetched rather than patched: the event names no destination, and the labels shown carry the
 * plugin's own name and version, which only the service knows. The read sets no loading flag,
 * so an arriving event cannot take the kind out of the picker and put it back while the form is
 * open; the option list is simply recomputed once the answer is in hand. Debounced, because
 * installing a package emits more than one event. No notice is raised — `design.md` has no
 * pattern for announcing that data caught up.
 */
useDebouncedEventRefresh(['plugin_catalog.changed'], loadDestinations)

/**
 * The `plugin` kind is offered only when something can serve it. A kind that always fails
 * because nothing is installed is worse than one that is not in the list. Browser push is made
 * by the first browser that turns it on (RD-1240-13), so it is offered only while one is edited.
 */
const kinds = computed(() => {
  const values = [
    'webhook', 'smtp', 'apprise',
    ...(destinations.value.length ? ['plugin'] : []),
    ...(form.kind === 'web_push' ? ['web_push'] : [])
  ] as const
  return values.map(value => ({ value, label: t(`notifications.kind.${value}`) }))
})

const destinationItems = computed(() =>
  destinations.value.map(destination => ({
    value: destination.plugin_id,
    label: withPluginVersion(destination.name, destination.version)
  }))
)

/**
 * The settings the chosen destination offers (RD-170-09), such as ntfy's priority per severity.
 * The manifest declares them and the service checks them when the target is saved; the labels
 * are the plugin's own codes `<slug>.setting.<name>` and `<slug>.choice.<value>`, and fall back
 * to the name and the value where a plugin ships none.
 */
const chosenDestination = computed(() =>
  destinations.value.find(destination => destination.plugin_id === config.value.plugin_id)
)

/** Stands for "not set" in a select, which cannot carry an empty value. */
const UNSET = '__unset__'

/**
 * The longest free text a setting takes on one line and on several (RD-1250-01); matches the
 * host's check in `crates/rd-plugin-host/src/manifest/settings.rs`.
 */
const MAX_SETTING_LINE = 256
const MAX_SETTING_TEXT = 4096

const destinationSettings = computed(() => {
  const destination = chosenDestination.value
  if (!destination) return []
  return destination.settings.map(setting => ({
    name: setting.name,
    label: pluginCodeText(`${destination.slug}.setting.${setting.name}`) ?? setting.name,
    description: pluginCodeText(`${destination.slug}.setting.${setting.name}.description`),
    // A setting that offers no values is free text, typed rather than picked (RD-1250-01).
    freeText: setting.choices.length === 0,
    multiline: setting.multiline,
    maxlength: setting.multiline ? MAX_SETTING_TEXT : MAX_SETTING_LINE,
    textFallback: setting.default ?? '',
    fallback: setting.default ?? UNSET,
    items: [
      ...(setting.default == null ? [{ value: UNSET, label: t('notifications.target.setting_unset') }] : []),
      ...setting.choices.map(value => ({
        value,
        label: pluginCodeText(`${destination.slug}.choice.${value}`) ?? value
      }))
    ]
  }))
})

function storedSettings(): Record<string, string> {
  const stored = config.value.settings
  return stored !== null && typeof stored === 'object' ? { ...(stored as Record<string, string>) } : {}
}

/** Unset, or free text emptied: the setting falls back to its default. */
function setSetting(name: string, value: unknown): void {
  const settings = storedSettings()
  if (value === UNSET || value === '') delete settings[name]
  else settings[name] = String(value)
  setConfig('settings', settings)
}

/** Another destination has other settings; the previous one's would be refused on save. */
function chooseDestination(pluginId: unknown): void {
  const next: Record<string, unknown> = { ...config.value, plugin_id: pluginId }
  delete next.settings
  config.value = next
}

const tlsModes = computed(() =>
  (['starttls', 'tls', 'none'] as const).map(value => ({ value, label: t(`notifications.smtp.tls_${value}`) }))
)

/** The SMTP details live in the free-form config blob; edit them as named fields. */
const config = computed<Record<string, unknown>>({
  get: () => (form.config ?? {}) as Record<string, unknown>,
  set: (value) => { form.config = value }
})

function setConfig(key: string, value: unknown): void {
  config.value = { ...config.value, [key]: value }
}

/** The stored secret belongs to its address (RD-1650-08): another one asks for it, or leaves it behind. */
const secretMoved = computed(() => {
  const stored = targets.value.find(target => target.id === editingId.value)
  return Boolean(stored?.has_secret) && !sameNotificationAddress(stored!, form)
})
const secretRequired = computed(() => secretMoved.value && !form.clear_secret)

const secretDescription = computed(() => {
  if (secretRequired.value) return t('common.forms.credential_address_changed')
  if (editingId.value !== null && editingId.value === secretMissingId.value) return t('notifications.target.secret_copy')
  return editingId.value ? t('notifications.target.secret_keep') : t(`notifications.target.secret_${form.kind}_description`)
})

async function submit(): Promise<void> {
  message.value = null
  if (form.kind === 'smtp') {
    setConfig('to', recipients.value.split(',').map(entry => entry.trim()).filter(Boolean))
  }
  const saved = await list.submit({ ...form, secret: form.secret?.trim() || null, clear_secret: secretMoved.value && form.clear_secret === true })
  if (saved) emit('changed')
}

function edit(target: NotificationTarget): void {
  message.value = null
  secretMissingId.value = null
  list.edit(target)
  Object.assign(form, {
    name: target.name,
    kind: target.kind,
    enabled: target.enabled,
    endpoint: target.endpoint,
    config: target.config ?? {},
    // An omitted secret keeps the stored one; the field starts empty on purpose.
    secret: null,
    clear_secret: false
  })
  const to = (target.config as Record<string, unknown> | undefined)?.['to']
  recipients.value = Array.isArray(to) ? to.join(', ') : ''
  void focusForm()
}

async function test(target: NotificationTarget): Promise<void> {
  testing.value = target.id
  error.value = null
  message.value = null
  const response = await api.POST('/api/v1/notifications/targets/{id}/test', {
    params: { path: { id: target.id } }
  })
  testing.value = null
  if (!response.data) return void (error.value = responseError(response))
  if (response.data.ok) {
    message.value = t('notifications.target.test_ok', { name: target.name })
  } else {
    error.value = t('notifications.target.test_failed', {
      name: target.name,
      detail: response.data.detail ?? String(response.data.status ?? '')
    })
  }
}

/**
 * Copies a target — kind, address, settings — under a free name and opens the copy for editing
 * (RD-150-12). The secret is never copied: the browser never sees it, and two targets quietly
 * sharing one credential would be a surprise. The route takes a target without one, so the copy
 * is created as it is and its form says the secret has to be entered again. The rules that
 * point at the original stay with it.
 */
async function duplicate(target: NotificationTarget): Promise<void> {
  duplicatingId.value = target.id
  error.value = null
  message.value = null
  const response = await api.POST('/api/v1/notifications/targets', {
    body: {
      name: copyName(target.name, targets.value.map(entry => entry.name), MAX_TARGET_NAME),
      kind: target.kind,
      enabled: target.enabled,
      endpoint: target.endpoint,
      config: target.config ?? {},
      secret: null,
      clear_secret: false
    }
  })
  duplicatingId.value = null
  if (!response.data) return void (error.value = responseError(response))
  targets.value = [...targets.value, response.data]
  emit('changed')
  edit(response.data)
  if (target.has_secret) secretMissingId.value = response.data.id
}

async function remove(target: NotificationTarget): Promise<void> {
  if ((await list.remove(target)).removed) emit('changed')
}
</script>

<template>
  <UCard as="section" data-settings-anchor="notifications.targets">
    <FormListLayout :list-title="t('notifications.target.title')" :count="targets.length">
      <template #form>
        <SectionHeader
          :eyebrow="t('notifications.target.eyebrow')"
          :title="editingId ? t('notifications.target.form_edit') : t('notifications.target.form_new')"
        />
        <p class="mt-2 mb-2 text-xs leading-5 text-muted">{{ t('notifications.target.description') }}</p>
        <SettingsCrossLink class="mb-4" anchor="interface.browser_notifications" />
        <FormFeedback class="mb-3" :error="error" :message="message" />

        <form ref="formElement" class="grid gap-3" @submit.prevent="submit">
          <UFormField :label="t('notifications.target.kind_label')">
            <USelect v-model="form.kind" :items="kinds" value-key="value" class="w-full" />
          </UFormField>
          <UFormField :label="t('notifications.target.name_label')" required>
            <UInput v-model="form.name" required maxlength="100" class="w-full" icon="i-lucide-bell" />
          </UFormField>
          <!-- Browser push has no address and no secret: it sends to the subscribed browsers. -->
          <template v-if="form.kind === 'web_push'">
            <p class="text-xs leading-5 text-muted">{{ t('notifications.target.web_push_description') }}</p>
            <SettingsCrossLink anchor="interface.web_push" />
          </template>
          <template v-else>
            <UFormField :label="t(`notifications.target.endpoint_${form.kind}`)" :description="t(`notifications.target.endpoint_${form.kind}_description`)" required>
              <UInput v-model="form.endpoint" required class="w-full font-mono" icon="i-lucide-link" />
            </UFormField>
            <UFormField :label="t(`notifications.target.secret_${form.kind}`)" :description="secretDescription" :required="secretRequired">
              <SecretField v-model="form.secret" purpose="foreign" class="w-full font-mono" :required="secretRequired" :disabled="secretMoved && form.clear_secret" />
            </UFormField>
            <USwitch v-if="secretMoved" v-model="form.clear_secret" size="sm" :label="t('common.forms.credential_leave_out')" />
          </template>

          <UFormField
            v-if="form.kind === 'plugin'"
            :label="t('notifications.target.destination_label')"
            :description="t('notifications.target.destination_description')"
          >
            <USelect
              :model-value="String(config.plugin_id ?? '')"
              :items="destinationItems"
              value-key="value"
              class="w-full"
              data-testid="notification-destination"
              @update:model-value="chooseDestination($event)"
            />
          </UFormField>
          <template v-if="form.kind === 'plugin'">
            <UFormField
              v-for="setting in destinationSettings"
              :key="setting.name"
              :label="setting.label"
              :description="setting.description"
            >
              <UTextarea
                v-if="setting.freeText && setting.multiline"
                :model-value="storedSettings()[setting.name] ?? setting.textFallback"
                :maxlength="setting.maxlength"
                :rows="3"
                autoresize
                class="w-full font-mono"
                :data-testid="`notification-setting-${setting.name}`"
                @update:model-value="setSetting(setting.name, $event)"
              />
              <UInput
                v-else-if="setting.freeText"
                :model-value="storedSettings()[setting.name] ?? setting.textFallback"
                :maxlength="setting.maxlength"
                class="w-full font-mono"
                :data-testid="`notification-setting-${setting.name}`"
                @update:model-value="setSetting(setting.name, $event)"
              />
              <USelect
                v-else
                :model-value="storedSettings()[setting.name] ?? setting.fallback"
                :items="setting.items"
                value-key="value"
                class="w-full"
                :data-testid="`notification-setting-${setting.name}`"
                @update:model-value="setSetting(setting.name, $event)"
              />
            </UFormField>
          </template>

          <template v-if="form.kind === 'smtp'">
            <UFormField :label="t('notifications.smtp.from')">
              <UInput :model-value="String(config.from ?? '')" class="w-full font-mono" @update:model-value="setConfig('from', $event)" />
            </UFormField>
            <UFormField :label="t('notifications.smtp.to')" :description="t('notifications.smtp.to_description')">
              <UInput v-model="recipients" class="w-full font-mono" />
            </UFormField>
            <UFormField :label="t('notifications.smtp.username')">
              <UInput :model-value="String(config.username ?? '')" class="w-full font-mono" @update:model-value="setConfig('username', $event)" />
            </UFormField>
            <UFormField :label="t('notifications.smtp.tls')">
              <USelect :model-value="String(config.tls ?? 'starttls')" :items="tlsModes" value-key="value" class="w-full" @update:model-value="setConfig('tls', $event)" />
            </UFormField>
            <UFormField :label="t('notifications.smtp.port')" :description="t('notifications.smtp.port_description')">
              <UInputNumber :model-value="config.port as number | null | undefined" :min="1" :max="65535" :format-options="PLAIN" class="w-full" @update:model-value="setConfig('port', orNull($event))" />
            </UFormField>
          </template>

          <UFormField :label="t('notifications.target.enabled')" orientation="horizontal">
            <USwitch v-model="form.enabled" />
          </UFormField>
          <FormActions :editing="editingId !== null" :create-label="t('notifications.target.create')" :loading="pending" @cancel="list.reset" />
        </form>
      </template>
      <template #list>
        <div class="divide-y divide-muted border border-muted">
          <div v-for="target in targets" :key="target.id" class="flex flex-wrap items-center gap-x-3 gap-y-2 p-3" :class="editingRowClass(editingId === target.id, 'stripe')">
            <UIcon name="i-lucide-send" class="text-primary" />
            <div class="min-w-0 shrink grow basis-[200px]">
              <p class="text-sm font-medium text-highlighted">{{ target.name }}</p>
              <p class="truncate font-mono text-2xs text-muted">{{ target.endpoint }}</p>
            </div>
            <!-- The badges and actions wrap under the name as one group on a narrow screen. -->
            <div class="ms-auto flex flex-wrap items-center justify-end gap-2">
            <UBadge v-if="editingId === target.id" color="primary" variant="subtle">{{ t('common.editing') }}</UBadge>
            <UBadge color="neutral" variant="subtle">{{ t(`notifications.kind.${target.kind}`) }}</UBadge>
            <UBadge v-if="!target.enabled" color="neutral" variant="outline">{{ t('notifications.target.disabled') }}</UBadge>
            <UButton size="xs" color="neutral" variant="ghost" icon="i-lucide-send-horizontal" :label="t('common.actions.test')" :title="t('notifications.target.test')" :loading="testing === target.id" @click="test(target)" />
            <UButton size="xs" color="neutral" variant="ghost" icon="i-lucide-copy-plus" :label="t('common.actions.duplicate')" :title="t('common.duplicate_hint')" :loading="duplicatingId === target.id" @click="duplicate(target)" />
            <UButton size="xs" color="neutral" variant="ghost" icon="i-lucide-pencil" :aria-label="t('common.actions.edit')" :title="t('common.actions.edit')" @click="edit(target)" />
            <UButton size="xs" color="error" variant="ghost" icon="i-lucide-trash-2" :aria-label="t('common.actions.delete')" :title="t('common.actions.delete')" @click="remove(target)" />
            </div>
          </div>
          <DataState :loading="props.loading" :error="props.loadError" :empty="!targets.length" variant="inline" class="p-5">
            <UEmpty :description="t('notifications.target.empty')" />
          </DataState>
        </div>
      </template>
    </FormListLayout>
  </UCard>
</template>
