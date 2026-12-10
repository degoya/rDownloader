/**
 * English is a chunk of its own (RD-1560-24, owner 2026-12-09): fetched before the first paint
 * only where it is the language or the language is unfinished, after it everywhere else, and
 * still the layer a missing text — a plugin's, as a rule — falls back to.
 *
 * The other tests have English from the first import (`vitest.config.ts`); this one starts as
 * the build does, without it, and with French marked unfinished.
 */
import { beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('@/i18n/englishAtStart', () => ({ ENGLISH_AT_START: {} }))
vi.mock('./languages', async (original) => ({
  ...(await original<typeof import('./languages')>()),
  isInProgress: (code: string) => code === 'fr'
}))

const KEY = 'common.actions.cancel'

/** The module afresh, as a page load has it. */
async function freshI18n() {
  vi.resetModules()
  return import('./index')
}

describe('English as the fallback chunk', () => {
  beforeEach(() => {
    localStorage.clear()
  })

  it('starts without English in the bundle', async () => {
    const { i18n, needsEnglishFirst } = await freshI18n()
    expect(Object.keys(i18n.global.getLocaleMessage('en'))).toHaveLength(0)
    expect(needsEnglishFirst('en')).toBe(true)
    expect(needsEnglishFirst('fr')).toBe(true)
    expect(needsEnglishFirst('de')).toBe(false)
  })

  it('has English in place before it shows English', async () => {
    const { i18n, setLocale, currentLocale } = await freshI18n()
    await setLocale('en', { remember: false })
    expect(currentLocale()).toBe('en')
    expect(i18n.global.te(KEY, 'en')).toBe(true)
  })

  it('has English in place before it shows an unfinished language', async () => {
    const { i18n, setLocale, currentLocale } = await freshI18n()
    await setLocale('fr', { remember: false })
    expect(currentLocale()).toBe('fr')
    expect(i18n.global.te(KEY, 'en')).toBe(true)
  })

  it('shows a complete language first and fetches English after it, for what the language lacks', async () => {
    const { i18n, setLocale, currentLocale } = await freshI18n()
    await setLocale('de', { remember: false })
    expect(currentLocale()).toBe('de')
    expect(i18n.global.t(KEY)).toBe(i18n.global.tm(KEY))

    await vi.waitFor(() => expect(i18n.global.te(KEY, 'en')).toBe(true))
    // A plugin that ships English alone: its text shows in English, not as its key.
    i18n.global.mergeLocaleMessage('en', { plugin_example: { title: 'Example title' } })
    expect(i18n.global.t('plugin_example.title')).toBe('Example title')
  })
})
