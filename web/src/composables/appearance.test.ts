/**
 * Which theme and accent are in force (RD-1750-01): this browser's own, or the service's while it
 * follows. `theme-boot.js` decides the same for the first paint, before any module runs, so every
 * case is put to both.
 */
import { readFileSync } from 'node:fs'

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { effectScope, nextTick, type EffectScope } from 'vue'

import { brightnessOf, familyOf, PALETTES, settingOf, THEME_SETTINGS, themeOf, THEMES, type ThemeName } from '@/themes'

const BOOT = readFileSync('public/theme-boot.js', 'utf8')
const root = document.documentElement
let systemDark = false
/** The page before is closed: storage events would have it paint into this one. */
let page: EffectScope | undefined

function clear(): void {
  localStorage.clear()
  root.className = ''
  for (const key of Object.keys(root.dataset)) delete root.dataset[key]
}

const painted = () => ({ theme: root.dataset.theme, palette: root.dataset.palette, dark: root.classList.contains('dark') })

function boot(): void {
  // The file as the page runs it.
  new Function(BOOT)()
}

/** A fresh page: the first paint, then the application, which must agree with it. */
async function load() {
  boot()
  const first = painted()
  vi.resetModules()
  const appearance = await import('./appearance')
  page?.stop()
  page = effectScope(true)
  page.run(() => appearance.applyAppearance())
  await nextTick()
  expect(painted()).toEqual(first)
  return { ...appearance, ...appearance.useAppearance() }
}

beforeEach(() => {
  clear()
  systemDark = false
  vi.stubGlobal('matchMedia', (query: string) => ({
    matches: query.includes('dark') && systemDark, media: query, addEventListener: () => {}, removeEventListener: () => {}
  }))
})

afterEach(() => {
  page?.stop()
  vi.unstubAllGlobals()
  clear()
})

describe('the first paint and the application', () => {
  it.each(Object.keys(THEMES) as ThemeName[])('agree on %s, chosen here or by the service', async (theme) => {
    localStorage.setItem('rd-theme', theme)
    await load()
    expect(painted()).toEqual({ theme, palette: 'design', dark: THEMES[theme].base === 'dark' })

    clear()
    root.dataset.serverTheme = theme
    await load()
    expect(painted()).toEqual({ theme, palette: 'design', dark: THEMES[theme].base === 'dark' })
  })

  it.each(Object.keys(PALETTES))('agree on the accent %s, chosen here or by the service', async (palette) => {
    localStorage.setItem('rd-accent', palette)
    await load()
    expect(root.dataset.palette).toBe(palette)

    clear()
    root.dataset.serverPalette = palette
    await load()
    expect(root.dataset.palette).toBe(palette)
  })

  it.each([true, false])('follow the operating system by default (dark: %s)', async (dark) => {
    systemDark = dark
    await load()
    expect(painted()).toEqual({ theme: dark ? 'dark' : 'light', palette: 'design', dark })
  })

  it.each(THEME_SETTINGS.filter(setting => brightnessOf(setting) === 'system').flatMap(setting => [[setting, true], [setting, false]] as const))('take the side of %s the operating system says (dark: %s)', async (family, dark) => {
    systemDark = dark
    const theme = themeOf(family, dark ? 'dark' : 'light')
    expect(THEMES[theme].base).toBe(dark ? 'dark' : 'light')
    localStorage.setItem('rd-theme', family)
    await load()
    expect(painted()).toEqual({ theme, palette: 'design', dark })

    clear()
    root.dataset.serverTheme = family
    await load()
    expect(painted()).toEqual({ theme, palette: 'design', dark })
  })

  it.each(THEME_SETTINGS)('agree on the service\'s %s in a brightness chosen here', async (served) => {
    const family = familyOf(served)
    for (const [choice, dark, base] of [
      ['server-light', true, 'light'], ['server-dark', false, 'dark'], ['server-system', true, 'dark'], ['server-system', false, 'light']
    ] as const) {
      clear()
      systemDark = dark
      root.dataset.serverTheme = served
      localStorage.setItem('rd-theme', choice)
      const { theme } = await load()
      expect(painted(), choice).toEqual({ theme: settingOf(family, base), palette: 'design', dark: base === 'dark' })
      expect(theme.value).toBe(choice)
    }
  })

  it('take a name they do not know as no choice', async () => {
    localStorage.setItem('rd-theme', 'server-neon')
    localStorage.setItem('rd-accent', 'constructor')
    root.dataset.serverTheme = 'sand'
    root.dataset.serverPalette = 'toString'
    await load()
    expect(painted()).toEqual({ theme: 'sand', palette: 'design', dark: false })
  })
})

describe('a choice made before the service kept one', () => {
  it('stays: a mode and an accent chosen in this browser win over the service', async () => {
    localStorage.setItem('vueuse-color-scheme', 'dark')
    localStorage.setItem('rd-color-palette', 'ocean')
    root.dataset.serverTheme = 'sand'
    root.dataset.serverPalette = 'rose'
    const { theme, palette } = await load()
    expect(painted()).toEqual({ theme: 'dark', palette: 'ocean', dark: true })
    expect([theme.value, palette.value]).toEqual(['dark', 'ocean'])
  })

  it('is none where only the defaults were stored: this browser follows the service', async () => {
    localStorage.setItem('vueuse-color-scheme', 'auto')
    localStorage.setItem('rd-color-palette', 'signal')
    root.dataset.serverTheme = 'oled'
    root.dataset.serverPalette = 'violet'
    const { theme, palette } = await load()
    expect(painted()).toEqual({ theme: 'oled', palette: 'violet', dark: true })
    expect([theme.value, palette.value]).toEqual(['server', 'server'])
  })

  it('is read once: following a dark theme of the service is no choice at the next load', async () => {
    root.dataset.serverTheme = 'midnight'
    await load()
    root.dataset.serverTheme = 'light'
    const { theme } = await load()
    expect(theme.value).toBe('server')
    expect(root.dataset.theme).toBe('light')
  })
})

it('follows a saved document at once, and a choice here departs from it and returns', async () => {
  const { theme, palette, setServerAppearance } = await load()
  setServerAppearance({ interface_theme: 'midnight', interface_palette: 'forest' })
  await nextTick()
  expect(painted()).toEqual({ theme: 'midnight', palette: 'forest', dark: true })

  theme.value = 'sand'
  palette.value = 'signal'
  await nextTick()
  expect(painted()).toEqual({ theme: 'sand', palette: 'signal', dark: false })
  setServerAppearance({ interface_theme: 'contrast', interface_palette: 'rose' })
  await nextTick()
  expect(painted()).toEqual({ theme: 'sand', palette: 'signal', dark: false })

  theme.value = 'server'
  palette.value = 'server'
  await nextTick()
  expect(painted()).toEqual({ theme: 'contrast', palette: 'rose', dark: true })
})

it('the service knows exactly these names', () => {
  // The two lists in Rust that saving checks and the start page is written from.
  const source = readFileSync('../crates/rd-api-core/src/interface_appearance.rs', 'utf8')
  const names = (list: string) => [...(new RegExp(`${list}[^=]*= &\\[([^\\]]*)\\]`).exec(source)?.[1] ?? '').matchAll(/"([^"]+)"/g)].map(match => match[1])
  expect(names('INTERFACE_THEMES')).toEqual([...THEME_SETTINGS])
  expect(names('INTERFACE_PALETTES')).toEqual(Object.keys(PALETTES))
})
