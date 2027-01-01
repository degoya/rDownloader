/**
 * The language and theme choice at the bottom of the sidebar (RD-110-32).
 *
 * Expanded, two selects; collapsed, one gear that opens a menu holding both. The Nuxt UI
 * components cannot be imported here (see `ControlRoomLayout.test.ts`), so the menu stub
 * renders every item as a button that calls the item's `onSelect` — what the real
 * `UDropdownMenu` does when an item is chosen. What is covered is this component's own
 * wiring: the face and name of the gear, the items it offers and where a choice lands.
 */
import { fireEvent, screen } from '@testing-library/vue'
import axe from 'axe-core'
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest'
import { apiClientMock } from '@/test/mocks'

vi.mock('@/api/client', () => apiClientMock({ GET: vi.fn(async () => ({ data: undefined })), responseError: vi.fn() }))

import PreferencesFooter from './PreferencesFooter.vue'
import { useAppearance } from '@/composables/appearance'
import { i18n, languageItems, REQUIRED_LOCALES } from '@/i18n'
import { loadEveryLocale } from '@/test/locales'
import { mountComponent } from '@/test/mount'

beforeAll(loadEveryLocale)

const stubs = {
  UButton: { template: '<button type="button" v-bind="$attrs" />' },
  UDropdownMenu: {
    props: ['items'],
    template: `<div><slot />
      <div v-for="(group, index) in items" :key="index" data-testid="menu-group">
        <button v-for="item in group.flatMap(entry => entry.children ?? [entry])" :key="item.label" type="button" :disabled="item.disabled" :data-checked="String(item.checked)" @click="item.onSelect()"><slot v-if="item.slot" :name="item.slot + '-leading'" :item="item" />{{ item.label }}</button>
      </div>
    </div>`
  },
  USelect: { props: ['modelValue', 'items', 'size', 'icon'], template: '<select v-bind="$attrs" />' }
}

function mount(collapsed: boolean) {
  return mountComponent(PreferencesFooter, { props: { collapsed }, i18n, stubs })
}

async function violations(container: Element): Promise<string> {
  const results = await axe.run(container, { rules: { region: { enabled: false } } })
  return results.violations
    .map(violation => `${violation.id}: ${violation.help} (${violation.nodes.length} node(s))`)
    .join('\n')
}

const { theme } = useAppearance()

beforeEach(() => {
  i18n.global.locale.value = 'en'
  theme.value = 'system'
})

afterEach(() => {
  i18n.global.locale.value = 'en'
  theme.value = 'system'
})

describe('expanded', () => {
  it('offers language, theme and brightness as named selects and no gear', async () => {
    const { container } = mount(false)

    expect(screen.getByRole('combobox', { name: 'Language' })).toBeTruthy()
    expect(screen.getByRole('combobox', { name: 'Theme' })).toBeTruthy()
    expect(screen.getByRole('combobox', { name: 'Brightness' })).toBeTruthy()
    expect(screen.queryByRole('button')).toBeNull()
    expect(await violations(container)).toBe('')
  })
})

describe('collapsed', () => {
  it('shows a gear named for both choices, not the theme icon named for one', async () => {
    const { container } = mount(true)

    const gear = screen.getByRole('button', { name: 'Language and theme' })
    expect(gear.getAttribute('icon')).toBe('i-lucide-settings-2')
    expect(gear.getAttribute('title')).toBe('Language and theme')
    expect(screen.queryByRole('combobox')).toBeNull()
    expect(await violations(container)).toBe('')
  })

  it('names the gear in every required language', () => {
    const names = new Set<string>()
    for (const locale of REQUIRED_LOCALES) {
      i18n.global.locale.value = locale
      const name = i18n.global.t('common.preferences.language_and_theme')
      expect(name).not.toBe('common.preferences.language_and_theme')
      names.add(name)
    }
    expect(names.size).toBe(REQUIRED_LOCALES.length)
  })

  it('keeps every language, theme and brightness selectable behind the gear', async () => {
    mount(true)

    const groups = screen.getAllByTestId('menu-group')
    expect(groups).toHaveLength(3)
    const labels = (group: HTMLElement) => Array.from(group.querySelectorAll('button')).map(button => button.textContent?.trim())
    // Each language under its own name, from the language list rather than a catalogue.
    expect(labels(groups[0]!)).toEqual(languageItems(i18n.global.t).map(item => item.label))
    expect(labels(groups[1]!)).toEqual([
      'Server (Standard)', 'Standard', 'Midnight', 'OLED', 'Sand', 'High contrast', 'Solarized', 'Nord', 'Gruvbox', 'Dracula',
      'Catppuccin', 'Tokyo Night', 'Everforest', 'Rosé Pine', 'Kanagawa', 'Ayu', 'Slate'
    ])
    expect(labels(groups[2]!)).toEqual(['System', 'Light', 'Dark'])

    // The current choice is the checked one: English, the standard theme and System to begin with.
    expect(screen.getByRole('button', { name: 'English' }).dataset.checked).toBe('true')
    expect(screen.getByRole('button', { name: 'Standard' }).dataset.checked).toBe('true')
    expect(screen.getByRole('button', { name: 'System' }).dataset.checked).toBe('true')

    await fireEvent.click(screen.getByRole('button', { name: 'Deutsch' }))
    expect(i18n.global.locale.value).toBe('de')
    expect(screen.getByRole('button', { name: 'Deutsch' }).dataset.checked).toBe('true')
    expect(screen.getByRole('button', { name: 'English' }).dataset.checked).toBe('false')

    await fireEvent.click(screen.getByRole('button', { name: 'Dunkel' }))
    expect(theme.value).toBe('dark')
    expect(screen.getByRole('button', { name: 'Dunkel' }).dataset.checked).toBe('true')
  })

  it('keeps the brightness from one theme to the next, and every theme has all three', async () => {
    mount(true)
    const choose = (name: string) => fireEvent.click(screen.getByRole('button', { name }))

    await choose('Nord')
    expect(theme.value).toBe('nord')
    await choose('Dark')
    expect(theme.value).toBe('nord-dark')
    await choose('Rosé Pine')
    expect(theme.value).toBe('rose-pine-dark')

    await choose('Sand')
    expect(theme.value).toBe('sand-dark')
    await choose('System')
    expect(theme.value).toBe('sand-system')
    await choose('Midnight')
    expect(theme.value).toBe('midnight-system')
    await choose('Dark')
    // The name stored since 1.75.
    expect(theme.value).toBe('midnight')
    await choose('Light')
    expect(theme.value).toBe('midnight-light')
  })

  it('chooses the brightness while the theme is the service\'s, and gives it back', async () => {
    mount(true)
    const choose = (name: string) => fireEvent.click(screen.getByRole('button', { name }))
    const checked = (name: string) => screen.getByRole('button', { name }).dataset.checked

    expect(screen.queryByRole('button', { name: 'Server (System)' })).toBeNull()
    await choose('Server (Standard)')
    expect(theme.value).toBe('server')
    expect(checked('Server (System)')).toBe('true')
    await choose('Light')
    expect(theme.value).toBe('server-light')
    expect([checked('Server (Standard)'), checked('Light'), checked('Server (System)')]).toEqual(['true', 'true', 'false'])
    await choose('Server (System)')
    expect(theme.value).toBe('server')
  })

  it('shows each theme with its own colours', () => {
    mount(true)
    // The side this machine would take: light here.
    const parts = [...screen.getByRole('button', { name: 'Midnight' }).querySelectorAll<HTMLElement>('span span')].map(part => part.style.background)
    expect(parts).toEqual(['rgb(247, 249, 255)', 'rgb(226, 232, 252)', 'rgb(44, 58, 114)', 'rgb(19, 93, 92)'])
  })
})
