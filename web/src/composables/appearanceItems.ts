import { computed, type Ref } from 'vue'
import { useI18n } from 'vue-i18n'

import { FOLLOW_SERVER, useAppearance, type Follow } from '@/composables/appearance'
import {
  brightnessOf, FAMILIES, familyOf, hasBothSides, isThemeSetting, PALETTES, properName, settingOf, THEMES,
  type Brightness, type ColorPalette, type Family, type Swatch, type ThemeSetting
} from '@/themes'

export interface FamilyItem { label: string, value: Family | Follow, swatch: Swatch }

/**
 * The theme pickers over one stored name (RD-1750-01): a family once in the list, and beside it
 * how bright it is. `model` holds a theme setting, or `server` where this browser may follow.
 */
export function useThemeChoice(model: Ref<string>) {
  const { serverTheme, shown } = useAppearance()
  /** What applies: the choice itself, the service's while following, System for an unknown name. */
  const setting = computed<ThemeSetting>(() => {
    if (model.value === FOLLOW_SERVER) return serverTheme.value
    return isThemeSetting(model.value) ? model.value : 'system'
  })
  const family = computed<Family | Follow>({
    get: () => model.value === FOLLOW_SERVER ? FOLLOW_SERVER : familyOf(setting.value),
    set: (value) => {
      if (value === FOLLOW_SERVER) {
        model.value = value
        return
      }
      // A chosen brightness stays; the one side of a theme that has no other was no choice.
      model.value = settingOf(value, hasBothSides(familyOf(setting.value)) ? brightnessOf(setting.value) : 'system')
    }
  })
  const brightness = computed<Brightness>({
    get: () => brightnessOf(setting.value),
    set: (value) => { model.value = settingOf(familyOf(setting.value), value) }
  })
  /** The service's theme is followed whole, and some themes have one side only. */
  const brightnessFixed = computed(() => model.value === FOLLOW_SERVER || !hasBothSides(familyOf(setting.value)))
  /** The accent the theme brings, for the entry that means it. */
  const ownAccent = computed(() => THEMES[shown(setting.value)].swatch.accent)
  return { family, brightness, brightnessFixed, ownAccent }
}

/** The entries of the theme and accent pickers, for this browser and for every device (RD-1750-01). */
export function useAppearanceItems() {
  const { t } = useI18n()
  const { serverTheme, serverPalette, shown } = useAppearance()

  const familyName = (value: Family) => properName(value) ?? t(`common.preferences.theme_${value}`)
  const paletteName = (value: ColorPalette) => t(`settings.appearance.palette.${value}`)
  /** One name for a whole setting: "Dark", "Midnight", "Nord, Dark". */
  const themeName = (value: ThemeSetting) => {
    const family = familyOf(value)
    const brightness = t(`common.preferences.theme_${brightnessOf(value)}`)
    if (family === 'standard') return brightness
    return hasBothSides(family) ? `${familyName(family)}, ${brightness}` : familyName(family)
  }
  /** The name of the theme a browser takes that follows the service. */
  const followedTheme = computed(() => themeName(serverTheme.value))
  /** The side of a family this machine would show. */
  const swatchOf = (value: ThemeSetting) => THEMES[shown(value)].swatch

  const sharedFamilyItems = computed<FamilyItem[]>(() => FAMILIES.map(value => ({
    label: familyName(value), value, swatch: swatchOf(settingOf(value, 'system'))
  })))
  const familyItems = computed<FamilyItem[]>(() => [
    { label: t('common.preferences.follow_server', { name: followedTheme.value }), value: FOLLOW_SERVER, swatch: swatchOf(serverTheme.value) },
    ...sharedFamilyItems.value
  ])
  const brightnessItems = computed(() => ([['system', 'i-lucide-monitor'], ['light', 'i-lucide-sun'], ['dark', 'i-lucide-moon']] as const)
    .map(([value, icon]) => ({ label: t(`common.preferences.theme_${value}`), value, icon })))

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
  return { followedTheme, familyItems, sharedFamilyItems, brightnessItems, paletteItems, sharedPaletteItems }
}
