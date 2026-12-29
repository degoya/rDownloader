import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { nextTick, reactive } from 'vue'

import { apiClientMock } from '@/test/mocks'
import { settingsPassword, signInStoredOff } from '@/composables/settingsPassword'
import { useSessionStore } from '@/stores/session'
import { mountComponent } from '@/test/mount'

vi.mock('@/api/client', () => apiClientMock())

const { default: SettingsAdminLoginCard } = await import('./SettingsAdminLoginCard.vue')

describe('switching the sign-in off (RD-1750-06)', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
    signInStoredOff.value = false
    settingsPassword.value = ''
  })

  it('asks for the password only while the change is unsaved, and forgets it when switched back', async () => {
    useSessionStore().signedInWith = 'password'
    const modelValue = reactive({ admin_login_disabled: false })
    const { queryByTestId } = mountComponent(SettingsAdminLoginCard, { props: { modelValue: modelValue as never }, keepPinia: true })
    expect(queryByTestId('new-access-confirmation')).toBeNull()
    modelValue.admin_login_disabled = true
    await nextTick()
    expect(queryByTestId('new-access-confirmation')).not.toBeNull()
    settingsPassword.value = 'typed'
    modelValue.admin_login_disabled = false
    await nextTick()
    expect(queryByTestId('new-access-confirmation')).toBeNull()
    expect(settingsPassword.value).toBe('')
    modelValue.admin_login_disabled = true
    signInStoredOff.value = true
    await nextTick()
    expect(queryByTestId('new-access-confirmation')).toBeNull()
  })
})
