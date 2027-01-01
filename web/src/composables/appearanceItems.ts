import { computed, type Ref } from 'vue'
import { useI18n } from 'vue-i18n'

import { FOLLOW_SERVER, followsServer, useAppearance, type Follow } from '@/composables/appearance'
import {
  brightnessOf, FAMILIES, familyOf, isThemeSetting, PALETTES, properName, settingOf, THEMES,
  type Brightness, type ColorPalette, type Family, type Swatch, type ThemeSetting
} from '@/themes'

export interface FamilyItem { label: string, value: Family | Follow, swatch: Swatch }
export interface BrightnessItem { label: string, value: Brightness | Follow, icon: string }

const BRIGHTNESS_ICONS: Record<Brightness, string> = { system: 'i-lucide-monitor', light: 'i-lucide-sun', dark: 'i-lucide-moon' }

/**
 * The theme pickers over one stored name (RD-1750-01): a family once in the list, and beside it
 * how bright it is. `model` holds a theme setting, or a way to follow where this browser may.
 */
export function useThemeChoice(model: Ref<string>) {
  const { shown, meant } = useAppearance()
  /** What applies: the choice itself, the service's while following, System for an unknown name. */
  const setting = computed<ThemeSetting>(() => followsServer(model.value) || isThemeSetting(model.value) ? meant(model.value) : 'system')
  const following = computed(() => followsServer(model.value))
  const family = computed<Family | Follow>({
    get: () => following.value ? FOLLOW_SERVER : familyOf(setting.value),
    // A chosen brightness stays from one family to the next; the service's theme comes with its own.
    set: (value) => { model.value = value === FOLLOW_SERVER ? value : settingOf(value, brightnessOf(setting.value)) }
  })
  const brightness = computed<Brightness | Follow>({
    get: () => model.value === FOLLOW_SERVER ? FOLLOW_SERVER : brightnessOf(setting.value),
    set: (value) => {
      if (value === FOLLOW_SERVER) model.value = value
      else model.value = following.value ? `${FOLLOW_SERVER}-${value}` : settingOf(familyOf(setting.value), value)
    }
  })
  /** The accent the theme brings, for the entry that means it. */
  const ownAccent = computed(() => THEMES[shown(setting.value)].swatch.accent)
  return { family, brightness, following, ownAccent }
}

/** The entries of the theme and accent pickers, for this browser and for every device (RD-1750-01). */
export function useAppearanceItems() {
  const { t } = useI18n()
  const { serverTheme, serverPalette, shown } = useAppearance()

  const familyName = (value: Family) => properName(value) ?? t(`common.preferences.theme_${value}`)
  const paletteName = (value: ColorPalette) => t(`settings.appearance.palette.${value}`)
  /** The two names of what a browser takes that follows the service. */
  const followedTheme = computed(() => familyName(familyOf(serverTheme.value)))
  const followedBrightness = computed(() => t(`common.preferences.theme_${brightnessOf(serverTheme.value)}`))
  /** The side of a family this machine would show. */
  const swatchOf = (value: ThemeSetting) => THEMES[shown(value)].swatch

  const sharedFamilyItems = computed<FamilyItem[]>(() => FAMILIES.map(value => ({
    label: familyName(value), value, swatch: swatchOf(settingOf(value, 'system'))
  })))
  const familyItems = computed<FamilyItem[]>(() => [
    { label: t('common.preferences.follow_server', { name: followedTheme.value }), value: FOLLOW_SERVER, swatch: swatchOf(serverTheme.value) },
    ...sharedFamilyItems.value
  ])
  const sharedBrightnessItems = computed<BrightnessItem[]>(() => (['system', 'light', 'dark'] as const)
    .map(value => ({ label: t(`common.preferences.theme_${value}`), value, icon: BRIGHTNESS_ICONS[value] })))
  /** While the theme is the service's, its brightness is the first choice. */
  const brightnessItems = (following: boolean): BrightnessItem[] => following
    ? [{ label: t('common.preferences.follow_server', { name: followedBrightness.value }), value: FOLLOW_SERVER, icon: BRIGHTNESS_ICONS[brightnessOf(serverTheme.value)] }, ...sharedBrightnessItems.value]
    : sharedBrightnessItems.value

  /** `own` is the accent of the theme beside the picker. */
  const paletteSwatch = (value: ColorPalette, own: string) => {
    const scale = PALETTES[value]
    // The colour an accent is recognised by, shade 500.
    return scale === null ? own : 'var(--color-' + scale + '-500)'
  }
  const sharedPaletteItems = (own: string) => (Object.keys(PALETTES) as ColorPalette[]).map(value => ({
    label: paletteName(value), value, swatch: paletteSwatch(value, own)
  }))
  const paletteItems = (own: string): { label: string, value: ColorPalette | Follow, swatch: string }[] => [
    { label: t('common.preferences.follow_server', { name: paletteName(serverPalette.value) }), value: FOLLOW_SERVER, swatch: paletteSwatch(serverPalette.value, own) },
    ...sharedPaletteItems(own)
  ]
  return { followedTheme, followedBrightness, familyItems, sharedFamilyItems, brightnessItems, sharedBrightnessItems, paletteItems, sharedPaletteItems }
}
