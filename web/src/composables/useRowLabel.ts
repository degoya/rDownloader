import { useI18n } from 'vue-i18n'

/**
 * The accessible name of a control that repeats on every row — its checkbox, its drag handle —
 * with the row it belongs to (RD-1650-24): "Select link: movie.mkv", not twenty times "Select
 * link". The visible title keeps the action alone.
 */
export function useRowLabel(): (action: string, name: string) => string {
  const { t } = useI18n()
  return (action, name) => t('common.a11y.row_action', { action, name })
}
