/**
 * The "Push on this device" switch (RD-1240-13): outside a secure context it stays off, cannot be
 * turned on and says why, under the anchor the settings search finds it by.
 */
import { afterEach, describe, expect, it, vi } from 'vitest'

import notifications from '@/locales/en/notifications.json'
import settings from '@/locales/en/settings.json'
import { useWebPush } from '@/composables/useWebPush'
import { mountComponent, settle } from '@/test/mount'

vi.mock('@/api/webPush', () => ({
  webPushKey: vi.fn(),
  listWebPushSubscriptions: vi.fn(() => Promise.resolve({ ok: true, data: [] })),
  saveWebPushSubscription: vi.fn(),
  deleteWebPushSubscription: vi.fn()
}))

import SettingsWebPushField from './SettingsWebPushField.vue'

/** The field with its description slot, which the shared stub leaves out. */
const UFormField = {
  props: ['label'],
  template: '<div v-bind="$attrs"><label>{{ label }}<slot /></label><slot name="description" /></div>'
}

afterEach(() => {
  vi.unstubAllGlobals()
})

describe('SettingsWebPushField', () => {
  it('says that push needs a secure context and keeps the switch off', async () => {
    vi.stubGlobal('isSecureContext', false)
    const { container, findByTestId } = mountComponent(SettingsWebPushField, {
      messages: { settings, notifications },
      stubs: { UFormField }
    })

    const blocked = await findByTestId('web-push-blocked')
    expect(blocked.textContent).toBe(settings.web_push.insecure)
    const toggle = container.querySelector('[data-testid="web-push-switch"]')
    expect(toggle?.getAttribute('aria-checked')).toBe('false')
    expect(toggle?.hasAttribute('disabled')).toBe(true)
    expect(container.querySelector('[data-settings-anchor="interface.web_push"]')).not.toBeNull()
    expect(container.querySelector('[data-testid="web-push-events"]')).toBeNull()
  })

  // RD-1650-24: the rule behind the switch sends these five only once they are ticked in it.
  it('names the events the rule leaves out, and the rule', async () => {
    const description = { props: ['description'], template: '<div><p>{{ description }}</p><slot /></div>' }
    const { findByText } = mountComponent(SettingsWebPushField, {
      messages: { settings, notifications },
      stubs: { UFormField: description }
    })
    await settle()
    useWebPush().state.value = 'on'
    const hint = await findByText(/“Browser push” rule/)
    for (const event of ['download_started', 'links_added', 'queue_paused', 'queue_resumed', 'queue_finished'] as const) {
      expect(hint.textContent).toContain(notifications.event[event])
    }
  })
})
