/**
 * The LinkGrabber's page (RD-1120-23): the excluded domains and DLC from the "Collector" sub-tab
 * of Storage & rules and mirror detection from General; its display switches went to Interface.
 */
import { fireEvent, screen } from '@testing-library/vue'
import { describe, expect, it } from 'vitest'

import de from '@/locales/de/settings.json'
import settings from '@/locales/en/settings.json'
import es from '@/locales/es/settings.json'
import fr from '@/locales/fr/settings.json'
import { defaultSettings } from '@/settingsDefaults'
import { SETTINGS_SEARCH_ENTRIES } from '@/settingsSearch'
import { axeViolations } from '@/test/axe'
import { mountComponent } from '@/test/mount'

import SettingsLinkgrabberTab from './SettingsLinkgrabberTab.vue'

/** The LinkFilter card (RD-1240-09) loads and saves on its own; `SettingsLinkFilters.test.ts` has it. */
const stubs = { SettingsLinkFilters: { template: '<section data-testid="link-filters" data-settings-anchor="linkgrabber.link_filters" />' } }

/** The field with its description slot, where the warning stands. */
const fieldWithSentence = { template: '<div v-bind="$attrs"><slot /><p><slot name="description" /></p></div>' }

function mount(subTab?: string) {
  const props = subTab ? { modelValue: defaultSettings(), subTab } : { modelValue: defaultSettings() }
  return mountComponent(SettingsLinkgrabberTab, { messages: { settings }, props, stubs })
}

const panel = (container: Element, tab: string) => container.querySelector(`[data-tab="${tab}"]`) as HTMLElement

describe('SettingsLinkgrabberTab', () => {
  it('holds the blocklist, DLC and mirror detection, and no display switch', () => {
    const { container } = mount()

    for (const anchor of ['linkgrabber.blocklist', 'linkgrabber.excluded_domains', 'linkgrabber.dlc', 'linkgrabber.mirrors']) {
      expect(container.querySelector(`[data-settings-anchor="${anchor}"]`), anchor).not.toBeNull()
    }
    expect(screen.queryByText(settings.collector.indexer_images.enabled.label)).toBeNull()
    expect(screen.queryByText(settings.collector.nzb_hand_over.title)).toBeNull()
    expect(container.querySelector('h2')?.textContent?.trim()).toBe(settings.headers.linkgrabber.title)
    expect(screen.getByTestId('link-filters')).toBeTruthy()
  })

  it('names nothing "Collector" any more', () => {
    const { container } = mount()

    expect(container.textContent).not.toMatch(/Collector/)
  })

  it('switches mirror detection in the settings document', async () => {
    const model = { ...defaultSettings(), mirror_detection: true }
    const { container } = mountComponent(SettingsLinkgrabberTab, { messages: { settings }, props: { modelValue: model }, stubs })

    await fireEvent.click(container.querySelector('[data-settings-anchor="linkgrabber.mirrors"] [role="switch"]') as HTMLElement)
    expect(model.mirror_detection).toBe(false)
  })

  // RD-1640-02: on by default, and the text says what the hoster gets to see.
  it('switches the check at the hoster', async () => {
    const model = defaultSettings()
    const { container } = mountComponent(SettingsLinkgrabberTab, { messages: { settings }, props: { modelValue: model }, stubs })
    const field = container.querySelector('[data-settings-anchor="linkgrabber.check_at_hoster"]') as HTMLElement
    expect(model.check_links_at_hoster).toBe(true)

    await fireEvent.click(field.querySelector('[role="switch"]') as HTMLElement)
    expect(model.check_links_at_hoster).toBe(false)
  })

  it.each([[de, 'IP-Adresse'], [settings, 'IP address'], [es, 'dirección IP'], [fr, 'adresse IP']])(
    'says in every language that the hoster sees the address', (catalogue, address) => {
      expect(catalogue.check_at_hoster.description).toContain(address)
    })

  // RD-1730-04: off by default, and the warning is there before anybody switches it on.
  it('switches the start of Click\'n\'Load links and warns beside the switch', async () => {
    const model = defaultSettings()
    const { container } = mountComponent(SettingsLinkgrabberTab, { messages: { settings }, props: { modelValue: model }, stubs: { ...stubs, UFormField: fieldWithSentence } })
    const field = container.querySelector('[data-settings-anchor="linkgrabber.click_and_load_autostart"]') as HTMLElement
    expect(model.click_and_load_autostart).toBe(false)
    expect(field.textContent).toContain(settings.click_and_load_autostart.warning)

    await fireEvent.click(field.querySelector('[role="switch"]') as HTMLElement)
    expect(model.click_and_load_autostart).toBe(true)
  })

  it.each([[de, 'Jede Webseite'], [settings, 'Any website'], [es, 'Cualquier sitio web'], [fr, 'N’importe quel site web']])(
    'says in every language that any website can send such links', (catalogue, warning) => {
      expect(catalogue.click_and_load_autostart.warning).toContain(warning)
    })

  // RD-1440-07: the package hand-over's two switches, both on by default.
  it('switches the package hand-over and the removal of handed-over links', async () => {
    const model = defaultSettings()
    const { container } = mountComponent(SettingsLinkgrabberTab, { messages: { settings }, props: { modelValue: model }, stubs })
    const card = container.querySelector('[data-settings-anchor="linkgrabber.hand_over"]') as HTMLElement
    expect(card.textContent).toContain(settings.collector.package_hand_over.remove.label)

    await fireEvent.click(card.querySelector('[data-testid="package-hand-over-remove"]') as HTMLElement)
    expect(model.linkgrabber_hand_over_remove_links).toBe(false)
    expect(model.linkgrabber_hand_over_enabled).toBe(true)
    await fireEvent.click(card.querySelector('[data-testid="package-hand-over-enabled"]') as HTMLElement)
    expect(model.linkgrabber_hand_over_enabled).toBe(false)
  })

  // RD-1240-26: one card per tab, the two switches for every link first.
  it('has the tabs General, Blocklist, Containers and LinkFilter, in that order, the first one open', () => {
    const { container, getAllByRole } = mount()

    expect(getAllByRole('tab').map(tab => tab.textContent?.trim())).toEqual([
      settings.subtabs.linkgrabber.general,
      settings.subtabs.linkgrabber.blocklist,
      settings.subtabs.linkgrabber.containers,
      settings.subtabs.linkgrabber.filters
    ])
    expect(panel(container, 'general').hidden).toBe(false)
    for (const tab of ['blocklist', 'containers', 'filters']) expect(panel(container, tab).hidden, tab).toBe(true)
  })

  it('opens the tab it is handed from the address and hands a chosen one back', async () => {
    const { container, getAllByRole, emitted } = mount('filters')

    expect(panel(container, 'filters').hidden).toBe(false)
    expect(panel(container, 'general').hidden).toBe(true)
    await fireEvent.click(getAllByRole('tab')[1] as HTMLElement)
    expect(emitted()['update:subTab']).toEqual([['blocklist']])
  })

  it('puts every card and field the search finds on the tab its entry names', () => {
    const { container } = mount()

    const entries = SETTINGS_SEARCH_ENTRIES.filter(entry => entry.section === 'linkgrabber')
    expect(entries).toHaveLength(9)
    for (const entry of entries) {
      expect(panel(container, entry.tab ?? '').querySelector(`[data-settings-anchor="${entry.id}"]`), entry.id).not.toBeNull()
    }
  })

  it('renders without an axe violation', async () => {
    const { container } = mount()

    expect(await axeViolations(container)).toBe('')
  })
})
