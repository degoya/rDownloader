/**
 * The English catalogues bundled into the entry: none (RD-1560-24). English is a chunk like every
 * other language, fetched where `needsEnglishFirst` says before the first paint, else after it.
 *
 * `vitest.config.ts` points this module at `src/test/englishAtStart.ts`, which bundles them, so the
 * global i18n instance speaks English as soon as a test imports it, as the app does once mounted.
 */
export const ENGLISH_AT_START: Record<string, { default: Record<string, unknown> }> = {}
