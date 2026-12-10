/**
 * The settings page shell (RD-1560-36): one header, one `UTabs` block for the pages with sub-tabs,
 * the page's own slots passed through.
 */
import { fireEvent } from '@testing-library/vue'
import { describe, expect, it } from 'vitest'
import { h } from 'vue'

import settings from '@/locales/en/settings.json'
import { mountComponent } from '@/test/mount'

import SettingsPage from './SettingsPage.vue'

/** Every component under `components/settings`, read as text. */
const sources = import.meta.glob<string>('./*.vue', { eager: true, query: '?raw', import: 'default' })

function mount(props: Record<string, unknown>, slots: Record<string, string>) {
  const parent = {
    render: () => h(SettingsPage, props as never, Object.fromEntries(Object.entries(slots)
      .map(([name, text]) => [name, () => h('p', { 'data-slot': name }, text)])))
  }
  return mountComponent(parent, { messages: { settings } })
}

describe('SettingsPage', () => {
  it('is the only place under components/settings that writes the tab block', () => {
    const withTabs = Object.entries(sources).filter(([, source]) => source.includes('<UTabs')).map(([path]) => path)
    expect(withTabs).toEqual(['./SettingsPage.vue'])
  })

  it('draws the section header and, for a page with sub-tabs, a tab per sub-tab with its slot and badge', async () => {
    const picked: string[] = []
    const { container, getAllByRole, getByRole } = mount(
      { section: 'bandwidth', subTab: 'profiles', badges: { profiles: 3 }, 'onUpdate:subTab': (tab: string) => picked.push(tab) },
      { status: 'live', profiles: 'list', schedule: 'plan', notices: 'alert', default: 'dialogs' }
    )

    expect(getByRole('heading').textContent).toBe(settings.headers.bandwidth.title)
    expect(getAllByRole('tab').map(tab => tab.textContent)).toEqual([
      settings.subtabs.bandwidth.status,
      `${settings.subtabs.bandwidth.profiles}3`,
      settings.subtabs.bandwidth.schedule
    ])
    expect(container.querySelector('[data-tab="profiles"] [data-slot="profiles"]')).not.toBeNull()
    expect((container.querySelector('[data-tab="status"]') as HTMLElement).hidden).toBe(true)
    // The notices stand above the tabs, what belongs to no tab after them.
    const order = [...container.querySelectorAll('[data-slot]')].map(node => node.getAttribute('data-slot'))
    expect(order.indexOf('notices')).toBe(0)
    expect(order.at(-1)).toBe('default')
    await fireEvent.click(getAllByRole('tab')[2] as HTMLElement)
    expect(picked).toEqual(['schedule'])
  })

  it('draws a page without sub-tabs as its header and its default slot, and takes another heading', () => {
    const { container, queryByRole, getByRole } = mount(
      { section: 'siterules', heading: 'settings.headers.unattended' },
      { default: 'content', actions: 'buttons' }
    )

    expect(queryByRole('tablist')).toBeNull()
    expect(getByRole('heading').textContent).toBe(settings.headers.unattended.title)
    expect(container.querySelector('[data-slot="default"]')).not.toBeNull()
    // Actions sit in the header row, beside the text.
    expect(container.querySelector('header [data-slot="actions"]')).not.toBeNull()
  })
})
