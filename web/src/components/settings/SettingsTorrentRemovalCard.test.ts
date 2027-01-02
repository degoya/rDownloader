/**
 * Whether Sonarr and Radarr may remove a finished torrent with its files (RD-1780-01): on by
 * default, and the card says what stays.
 */
import { fireEvent } from '@testing-library/vue'
import { describe, expect, it } from 'vitest'

import settings from '@/locales/en/settings.json'
import { defaultSettings } from '@/settingsDefaults'
import { axeViolations } from '@/test/axe'
import { describedField, mountComponent } from '@/test/mount'

import SettingsTorrentRemovalCard from './SettingsTorrentRemovalCard.vue'

function mount() {
  const model = { ...defaultSettings() }
  return { model, ...mountComponent(SettingsTorrentRemovalCard, { messages: { settings }, stubs: { UFormField: describedField }, props: { modelValue: model } }) }
}

describe('SettingsTorrentRemovalCard', () => {
  it('is on by default, says what stays and switches off', async () => {
    const { container, model } = mount()

    expect(model.client_torrent_removal).toBe(true)
    expect(container.textContent).toContain(settings.client_torrent_removal.enabled.description)
    await fireEvent.click(container.querySelector('[data-settings-anchor="clients.torrent_removal"] [role="switch"]') as HTMLElement)
    expect(model.client_torrent_removal).toBe(false)
  })

  it('renders without an axe violation', async () => {
    const { container } = mount()

    expect(await axeViolations(container)).toBe('')
  })
})
