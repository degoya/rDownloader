/**
 * The interface's themes and accents by name (RD-1750-01). What each looks like is
 * `assets/designs.json`, and `assets/themes.css` for Light, Dark and the accents; everything that
 * lists them — the pickers, the contrast test, the screenshots — reads this file.
 * `public/theme-boot.js` runs before any module and repeats the base of each theme;
 * `appearance.test.ts` holds the two together.
 */
import designs from './assets/designs.json'

export type Base = 'light' | 'dark'
/** What the operating system says, or one of the two for good. */
export type Brightness = 'system' | Base

/** The colours a theme is recognised by in a list. */
export interface Swatch { ground: string, surface: string, text: string, accent: string }
interface Theme { base: Base, ground: string, icon: string, swatch: Swatch }

/** The families with a light and a dark side, in the order the pickers show them. */
export const PAIRED_FAMILIES = [
  'solarized', 'nord', 'gruvbox', 'dracula', 'catppuccin', 'tokyo-night', 'everforest', 'rose-pine', 'kanagawa', 'ayu', 'slate'
] as const
type PairedFamily = typeof PAIRED_FAMILIES[number]

/** The colours of a design in `designs.json`. */
function design(id: string) {
  const found = designs.designs.find(entry => entry.id === id)
  if (!found) throw new Error(`designs.json has no ${id}`)
  return found
}

function swatchOf(id: string): Swatch {
  const { background, surface, text, accent } = design(id).colors
  return { ground: background, surface, text, accent }
}

const side = (family: PairedFamily, base: Base): [string, Theme] => [`${family}-${base}`, {
  base,
  ground: design(`${family}-${base}`).colors.background,
  icon: base === 'dark' ? 'i-lucide-moon' : 'i-lucide-sun',
  swatch: swatchOf(`${family}-${base}`)
}]

const OWN = {
  light: { base: 'light', ground: '#f8fafc', icon: 'i-lucide-sun', swatch: { ground: '#ffffff', surface: 'var(--color-slate-100)', text: 'var(--color-slate-700)', accent: 'var(--color-signal-800)' } },
  dark: { base: 'dark', ground: '#08151d', icon: 'i-lucide-moon', swatch: { ground: 'var(--color-slate-900)', surface: 'var(--color-slate-800)', text: 'var(--color-slate-200)', accent: 'var(--color-signal-400)' } },
  midnight: { base: 'dark', ground: '#0c1231', icon: 'i-lucide-moon-star', swatch: swatchOf('midnight-dark') },
  oled: { base: 'dark', ground: '#000000', icon: 'i-lucide-circle', swatch: swatchOf('oled-dark') },
  sand: { base: 'light', ground: '#fcf8ef', icon: 'i-lucide-sunset', swatch: swatchOf('sand-light') },
  contrast: { base: 'dark', ground: '#000000', icon: 'i-lucide-contrast', swatch: swatchOf('high-contrast-dark') }
} as const satisfies Record<string, Theme>

export type ThemeName = keyof typeof OWN | `${PairedFamily}-${Base}`

export const THEMES = {
  ...OWN,
  ...Object.fromEntries(PAIRED_FAMILIES.flatMap(family => [side(family, 'light'), side(family, 'dark')]))
} as Record<ThemeName, Theme>

/** `system` is Light or Dark and a family's bare name its light or dark side, as the operating system says. */
export type ThemeSetting = 'system' | ThemeName | PairedFamily

export const THEME_SETTINGS: readonly ThemeSetting[] = [
  'system',
  ...Object.keys(OWN) as (keyof typeof OWN)[],
  ...PAIRED_FAMILIES.flatMap(family => [family, `${family}-light`, `${family}-dark`] as const)
]

/** `standard` is Light and Dark. */
export const FAMILIES = ['standard', 'midnight', 'oled', 'sand', 'contrast', ...PAIRED_FAMILIES] as const
export type Family = typeof FAMILIES[number]

const isPaired = (value: string): value is PairedFamily => (PAIRED_FAMILIES as readonly string[]).includes(value)

/** Whether a family leaves its brightness to choose. */
export const hasBothSides = (family: Family): boolean => family === 'standard' || isPaired(family)

export function familyOf(setting: ThemeSetting): Family {
  if (setting === 'system' || setting === 'light' || setting === 'dark') return 'standard'
  return setting.replace(/-(light|dark)$/, '') as Family
}

export function brightnessOf(setting: ThemeSetting): Brightness {
  return setting === 'system' || isPaired(setting) ? 'system' : THEMES[setting].base
}

export function settingOf(family: Family, brightness: Brightness): ThemeSetting {
  if (family === 'standard') return brightness
  if (!isPaired(family)) return family
  return brightness === 'system' ? family : `${family}-${brightness}`
}

/** The theme a setting stands for under an operating system set to `system`. */
export function themeOf(setting: ThemeSetting, system: Base): ThemeName {
  if (setting === 'system') return system
  return isPaired(setting) ? `${setting}-${system}` : setting
}

/** A family's name where it is a proper one, the same in every language. */
export const properName = (family: Family): string | undefined => isPaired(family) ? design(`${family}-dark`).name : undefined

/** Each accent and the scale its swatch is taken from; `design` is the one the theme brings. */
export const PALETTES = {
  design: null,
  signal: 'signal',
  ocean: 'blue',
  violet: 'violet',
  forest: 'emerald',
  rose: 'rose',
  amber: 'amber'
} as const

export type ColorPalette = keyof typeof PALETTES

export const isThemeSetting = (value: unknown): value is ThemeSetting => (THEME_SETTINGS as readonly unknown[]).includes(value)
export const isPalette = (value: unknown): value is ColorPalette => typeof value === 'string' && Object.hasOwn(PALETTES, value)
