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

/**
 * The families whose bare name is one side of them, because it was stored before they had two
 * (RD-1760-03): whoever chose `midnight` keeps the dark one. The other side is `midnight-light`, and
 * `midnight-system` follows the operating system.
 */
const NAMED_SIDE = { midnight: 'dark', oled: 'dark', sand: 'light', contrast: 'dark' } as const
type NamedFamily = keyof typeof NAMED_SIDE

/** The families whose bare name follows the operating system, in the order the pickers show them. */
export const PAIRED_FAMILIES = [
  'solarized', 'nord', 'gruvbox', 'dracula', 'catppuccin', 'tokyo-night', 'everforest', 'rose-pine', 'kanagawa', 'ayu', 'slate'
] as const
type PairedFamily = typeof PAIRED_FAMILIES[number]
const isPaired = (value: string): value is PairedFamily => (PAIRED_FAMILIES as readonly string[]).includes(value)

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

const ownSide = (id: string, icon: string): Theme => ({
  base: design(id).dark ? 'dark' : 'light', ground: design(id).colors.background, icon, swatch: swatchOf(id)
})

const side = (family: PairedFamily, base: Base): [string, Theme] =>
  [`${family}-${base}`, ownSide(`${family}-${base}`, base === 'dark' ? 'i-lucide-moon' : 'i-lucide-sun')]

const OWN = {
  'light': { base: 'light', ground: '#f8fafc', icon: 'i-lucide-sun', swatch: { ground: '#ffffff', surface: 'var(--color-slate-100)', text: 'var(--color-slate-700)', accent: 'var(--color-signal-800)' } },
  'dark': { base: 'dark', ground: '#08151d', icon: 'i-lucide-moon', swatch: { ground: 'var(--color-slate-900)', surface: 'var(--color-slate-800)', text: 'var(--color-slate-200)', accent: 'var(--color-signal-400)' } },
  'midnight': ownSide('midnight-dark', 'i-lucide-moon-star'),
  'midnight-light': ownSide('midnight-light', 'i-lucide-sun'),
  'oled': ownSide('oled-dark', 'i-lucide-circle'),
  'oled-light': ownSide('oled-light', 'i-lucide-sun'),
  'sand': ownSide('sand-light', 'i-lucide-sunset'),
  'sand-dark': ownSide('sand-dark', 'i-lucide-moon'),
  'contrast': ownSide('high-contrast-dark', 'i-lucide-contrast'),
  'contrast-light': ownSide('high-contrast-light', 'i-lucide-contrast')
} satisfies Record<string, Theme>

export type ThemeName = keyof typeof OWN | `${PairedFamily}-${Base}`

export const THEMES = {
  ...OWN,
  ...Object.fromEntries(PAIRED_FAMILIES.flatMap(family => [side(family, 'light'), side(family, 'dark')]))
} as Record<ThemeName, Theme>

/** What follows the operating system: `system`, a paired family's bare name, and `midnight-system`. */
export type ThemeSetting = 'system' | ThemeName | PairedFamily | `${NamedFamily}-system`

const NAMED_FAMILIES = Object.keys(NAMED_SIDE) as NamedFamily[]

export const THEME_SETTINGS: readonly ThemeSetting[] = [
  'system', 'light', 'dark',
  ...NAMED_FAMILIES.flatMap(family => [family, settingOf(family, NAMED_SIDE[family] === 'dark' ? 'light' : 'dark'), `${family}-system` as const]),
  ...PAIRED_FAMILIES.flatMap(family => [family, `${family}-light`, `${family}-dark`] as const)
]

/** `standard` is Light and Dark. */
export const FAMILIES = ['standard', ...NAMED_FAMILIES, ...PAIRED_FAMILIES] as const
export type Family = 'standard' | NamedFamily | PairedFamily

export function familyOf(setting: ThemeSetting): Family {
  if (setting === 'system' || setting === 'light' || setting === 'dark') return 'standard'
  return setting.replace(/-(light|dark|system)$/, '') as Family
}

export function brightnessOf(setting: ThemeSetting): Brightness {
  return setting in THEMES ? THEMES[setting as ThemeName].base : 'system'
}

export function settingOf(family: Family, brightness: Base): ThemeName
export function settingOf(family: Family, brightness: Brightness): ThemeSetting
export function settingOf(family: Family, brightness: Brightness): ThemeSetting {
  if (family === 'standard') return brightness
  const bare = isPaired(family) ? 'system' : NAMED_SIDE[family]
  return (brightness === bare ? family : `${family}-${brightness}`) as ThemeSetting
}

/** The theme a setting stands for under an operating system set to `system`. */
export function themeOf(setting: ThemeSetting, system: Base): ThemeName {
  const brightness = brightnessOf(setting)
  return settingOf(familyOf(setting), brightness === 'system' ? system : brightness)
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
