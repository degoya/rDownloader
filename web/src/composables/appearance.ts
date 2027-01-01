/**
 * The theme and the accent in force (RD-1750-01). The service keeps one of each for every
 * browser; a browser may choose its own, or `server` to follow — `server-dark`, `server-light` and
 * `server-system` follow the service's theme in a brightness of this browser's own (RD-1760-03).
 *
 * The service names its choice on `<html>` (`data-server-theme`, `data-server-palette`), so the
 * sign-in page and the set-up assistant have it before anything can be asked; a saved or loaded
 * settings document corrects it (`setServerAppearance`). `public/theme-boot.js` works out the same
 * two names for the first paint.
 */
import { useColorMode, useLocalStorage } from '@vueuse/core'
import { computed, ref, watch } from 'vue'

import type { Settings } from '@/api/types'
import {
  brightnessOf, familyOf, isPalette, isThemeSetting, settingOf, THEMES, themeOf,
  type Brightness, type ColorPalette, type ThemeName, type ThemeSetting
} from '@/themes'

export const FOLLOW_SERVER = 'server'
export type Follow = typeof FOLLOW_SERVER
/** Following the service's theme, with or without its brightness. */
export type FollowTheme = Follow | `${Follow}-${Brightness}`

const FOLLOWS = new Set<unknown>([FOLLOW_SERVER, 'server-system', 'server-light', 'server-dark'])
export const followsServer = (value: unknown): value is FollowTheme => FOLLOWS.has(value)

const LEGACY_MODE_KEY = 'vueuse-color-scheme'
const LEGACY_PALETTE_KEY = 'rd-color-palette'

function read(key: string): string | null {
  try {
    return localStorage.getItem(key)
  } catch {
    return null
  }
}

/**
 * What a browser chose before the service kept a theme. It stored `auto` and `signal` without
 * being asked, so those two are no choice and follow the service, whose defaults look the same.
 */
function earlierTheme(): string {
  const mode = read(LEGACY_MODE_KEY)
  return mode === 'light' || mode === 'dark' ? mode : FOLLOW_SERVER
}

function earlierPalette(): string {
  const palette = read(LEGACY_PALETTE_KEY)
  return palette !== 'signal' && isPalette(palette) ? palette : FOLLOW_SERVER
}

const storedTheme = useLocalStorage<string>('rd-theme', earlierTheme())
const storedPalette = useLocalStorage<string>('rd-accent', earlierPalette())

const { serverTheme: namedTheme, serverPalette: namedPalette } = document.documentElement.dataset
const serverTheme = ref<ThemeSetting>(isThemeSetting(namedTheme) ? namedTheme : 'system')
const serverPalette = ref<ColorPalette>(isPalette(namedPalette) ? namedPalette : 'design')

/** Takes over what the settings document says; a name this build does not know is the default. */
export function setServerAppearance(settings: Partial<Pick<Settings, 'interface_theme' | 'interface_palette'>>): void {
  serverTheme.value = isThemeSetting(settings.interface_theme) ? settings.interface_theme : 'system'
  serverPalette.value = isPalette(settings.interface_palette) ? settings.interface_palette : 'design'
}

// Nuxt UI's plugin toggles `html.dark` from this very key, so it holds the base of the theme.
const mode = useColorMode({ storageKey: LEGACY_MODE_KEY, emitAuto: true })

/** The setting a stored choice means: itself, or the service's, in the brightness it names. */
function meant(choice: string): ThemeSetting {
  if (isThemeSetting(choice)) return choice
  if (!followsServer(choice) || choice === FOLLOW_SERVER) return serverTheme.value
  return settingOf(familyOf(serverTheme.value), choice.slice(FOLLOW_SERVER.length + 1) as Brightness)
}
const themeInForce = computed<ThemeSetting>(() => meant(storedTheme.value))
const paletteInForce = computed<ColorPalette>(() => isPalette(storedPalette.value) ? storedPalette.value : serverPalette.value)
/** The theme a setting shows on this machine now. */
const shown = (setting: ThemeSetting): ThemeName => themeOf(setting, mode.system.value)
const resolved = computed<ThemeName>(() => shown(themeInForce.value))

/** Paints the theme and the accent and keeps painting each change; called once from `main.ts`. */
export function applyAppearance(): void {
  watch(themeInForce, (theme) => {
    const brightness = brightnessOf(theme)
    mode.value = brightness === 'system' ? 'auto' : brightness
  }, { immediate: true, flush: 'sync' })
  watch(resolved, (theme) => {
    document.documentElement.dataset.theme = theme
    document.querySelector<HTMLMetaElement>('meta[name="theme-color"]')?.setAttribute('content', THEMES[theme].ground)
  }, { immediate: true, flush: 'sync' })
  watch(paletteInForce, (palette) => { document.documentElement.dataset.palette = palette }, { immediate: true, flush: 'sync' })
}

export function useAppearance() {
  /** This browser's choice, `server` or one of its three brightnesses while it follows. */
  const theme = computed<ThemeSetting | FollowTheme>({
    get: () => isThemeSetting(storedTheme.value) || followsServer(storedTheme.value) ? storedTheme.value : FOLLOW_SERVER,
    set: (value) => { storedTheme.value = value }
  })
  const palette = computed<ColorPalette | Follow>({
    get: () => isPalette(storedPalette.value) ? storedPalette.value : FOLLOW_SERVER,
    set: (value) => { storedPalette.value = value }
  })
  return { theme, palette, serverTheme, serverPalette, resolved, shown, meant }
}
