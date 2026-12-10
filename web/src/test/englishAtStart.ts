/**
 * The tests' `@/i18n/englishAtStart` (`vitest.config.ts`): English bundled, so the global i18n
 * instance has it from the first import, as the app has once it is mounted (RD-1560-24).
 */
export const ENGLISH_AT_START = import.meta.glob<{ default: Record<string, unknown> }>('../locales/en/*.json', { eager: true })
