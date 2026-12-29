/** The switch for removing replaced plugin versions by themselves (RD-1750-04). */
import { fireEvent, screen, waitFor } from '@testing-library/vue'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { apiClientMock } from '@/test/mocks'

import pluginsCatalogue from '@/locales/en/plugins.json'
import { useSettingsStore } from '@/stores/settings'
import { mountComponent } from '@/test/mount'

const get = vi.fn()
const patch = vi.fn()
vi.mock('@/api/client', () => apiClientMock({
  GET: (...args: unknown[]) => get(...args),
  PATCH: (...args: unknown[]) => patch(...args),
  responseError: () => 'refused'
}))

const { default: PluginAutoRemovalSwitch } = await import('./PluginAutoRemovalSwitch.vue')

const control = (): HTMLButtonElement => screen.getByRole<HTMLButtonElement>('switch', {
  name: pluginsCatalogue.installed.auto_removal.label
})

async function mounted(document: Record<string, unknown>): Promise<void> {
  get.mockResolvedValue({ data: document })
  mountComponent(PluginAutoRemovalSwitch, { messages: { plugins: pluginsCatalogue } })
  await useSettingsStore().fetchSettings()
  await waitFor(() => expect(control().disabled).toBe(false))
}

describe('PluginAutoRemovalSwitch', () => {
  beforeEach(() => {
    get.mockReset()
    patch.mockReset()
  })

  it('is on where the document says so and sends its own field alone', async () => {
    await mounted({ plugin_superseded_auto_remove: true, max_retries: 3 })
    expect(control().getAttribute('aria-checked')).toBe('true')

    patch.mockResolvedValue({ data: { plugin_superseded_auto_remove: false, max_retries: 3 } })
    await fireEvent.click(control())
    await waitFor(() => expect(control().getAttribute('aria-checked')).toBe('false'))
    expect(patch.mock.calls).toEqual([['/api/v1/settings', { body: { plugin_superseded_auto_remove: false } }]])
  })

  it('stays as it was and says why when the service refuses', async () => {
    await mounted({ plugin_superseded_auto_remove: false })
    patch.mockResolvedValue({ error: { code: 'auth.scope_insufficient' } })
    await fireEvent.click(control())
    await waitFor(() => expect(screen.getByRole('alert').textContent).toContain('refused'))
    expect(control().getAttribute('aria-checked')).toBe('false')
  })
})
