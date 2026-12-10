import { createI18n } from 'vue-i18n'

import { ENGLISH_AT_START } from '@/i18n/englishAtStart'

import { DATETIME_FORMATS, NUMBER_FORMATS } from './formats'
import { REQUIRED_LOCALES, SUPPORTED_LOCALES, isInProgress } from './languages'
import { PLURAL_RULES, groupCounters } from './plurals'
import { messageResolver } from './resolver'
import { loadPluginMessages } from './plugins'

export { LANGUAGES, REQUIRED_LOCALES, SUPPORTED_LOCALES, isInProgress, languageItems } from './languages'

type LocaleMessages = Record<string, never> | { [key: string]: string | LocaleMessages }

/** A code from `web/src/locales/languages.json`; the list is data, so the type is a string. */
export type AppLocale = string

const STORAGE_KEY = 'rd.locale'

type MessageTree = Record<string, unknown>

/**
 * Every `src/locales/<locale>/<domain>.json` file becomes the `<domain>` namespace.
 *
 * Every language is a chunk of its own, fetched the first time it is needed (RD-140-27); all four
 * in the main chunk were 1.3 MB of JSON nobody but one language's reader ever used. English, the
 * fallback, was the exception until RD-1560-24: 141 kB gzip in the entry of every reader. Now it
 * is fetched before the first paint only where it is needed then — it is the language, or the
 * language is unfinished and leans on it (`needsEnglishFirst`) — and after it everywhere else,
 * where it is the layer a plugin text the language lacks falls back to. A key a language does not
 * have resolves through `fallbackLocale`, so it shows English, never the raw key (RD-1100-09).
 *
 * `ENGLISH_AT_START` is empty in the build; the tests point it at the bundled catalogues
 * (`vitest.config.ts`), so the global instance speaks English as soon as a test imports it.
 */
const localeFiles = import.meta.glob<{ default: MessageTree }>('../locales/*/*.json')

function collect(entries: [string, MessageTree][]): Partial<Record<AppLocale, MessageTree>> {
  const messages: Partial<Record<AppLocale, MessageTree>> = {}
  for (const [path, tree] of entries) {
    const match = /\/locales\/([a-z]{2})\/([a-z_]+)\.json$/.exec(path)
    if (!match) continue
    const [, locale, domain] = match
    if (!locale || !domain || !isSupported(locale)) continue
    ;(messages[locale] ??= {})[domain] = tree
  }
  return messages
}

const englishAtStart = Object.entries(ENGLISH_AT_START).map(([path, module]) => [path, module.default] as [string, MessageTree])

/** Locales whose bundled catalogues are in vue-i18n. */
const loadedLocales = new Set<AppLocale>(englishAtStart.length ? ['en'] : [])

/**
 * Whether English has to be there before `locale` is shown (owner, 2026-12-09): it is the
 * language, or the language is unfinished and shows English for every key it lacks.
 */
export function needsEnglishFirst(locale: AppLocale): boolean {
  return locale === 'en' || isInProgress(locale)
}

/**
 * Brings `locale`'s bundled catalogues into vue-i18n, fetching its chunks on first use.
 *
 * Merged rather than set, so plugin translations that arrived first are not overwritten.
 */
export async function loadLocaleMessages(locale: AppLocale): Promise<void> {
  if (loadedLocales.has(locale)) return
  const prefix = `../locales/${locale}/`
  const entries = await Promise.all(
    Object.entries(localeFiles)
      .filter(([path]) => path.startsWith(prefix))
      .map(async ([path, load]) => [path, (await load()).default] as [string, MessageTree])
  )
  const tree = collect(entries)[locale] ?? {}
  i18n.global.mergeLocaleMessage(locale, tree as Record<string, unknown>)
  loadedLocales.add(locale)
}

function isSupported(value: string): value is AppLocale {
  return SUPPORTED_LOCALES.includes(value)
}

/**
 * Stored choice, else the first browser language we ship complete, else English.
 *
 * An unfinished language is offered in the picker but never chosen for the reader: a page half
 * in English is a choice to make, not one to be handed.
 */
export function detectLocale(): AppLocale {
  try {
    const stored = localStorage.getItem(STORAGE_KEY)
    if (stored && isSupported(stored)) return stored
  } catch {
    // storage unavailable
  }
  const candidates = typeof navigator === 'undefined' ? [] : navigator.languages ?? [navigator.language]
  for (const candidate of candidates) {
    const primary = candidate.toLowerCase().split('-')[0] ?? ''
    if (REQUIRED_LOCALES.includes(primary)) return primary
  }
  return 'en'
}

function perLocale<T>(value: T): Record<AppLocale, T> {
  return Object.fromEntries(SUPPORTED_LOCALES.map(locale => [locale, value]))
}

export const i18n = createI18n<false>({
  legacy: false,
  globalInjection: true,
  // English until `setLocale(detectLocale())` has the detected language's chunk (see main.ts).
  locale: 'en',
  fallbackLocale: 'en',
  messages: { en: (collect(englishAtStart).en ?? {}) as LocaleMessages },
  messageResolver,
  numberFormats: perLocale(NUMBER_FORMATS),
  datetimeFormats: perLocale(DATETIME_FORMATS),
  pluralRules: PLURAL_RULES,
  missingWarn: false,
  fallbackWarn: false
})

// Every `useI18n()` and `$t` is this composer, so a large counter is grouped wherever it is named.
const translate = i18n.global.t as (...args: unknown[]) => string
i18n.global.t = ((key: unknown, ...args: unknown[]) => translate(
  key,
  ...groupCounters(args, (value, locale) => locale ? i18n.global.n(value, 'integer', locale) : i18n.global.n(value, 'integer'))
)) as typeof i18n.global.t

/** The language asked for last, so a slow chunk cannot overturn a later choice. */
let requestedLocale: AppLocale | null = null

function applyLocale(locale: AppLocale, remember: boolean): void {
  i18n.global.locale.value = locale
  if (remember) {
    try {
      localStorage.setItem(STORAGE_KEY, locale)
    } catch {
      // storage unavailable
    }
  }
  if (typeof document !== 'undefined') document.documentElement.lang = locale
  void loadPluginMessages(locale)
}

/**
 * Switches the UI language, persists it and updates `<html lang>`.
 *
 * `remember: false` is the start of the app, which applies the detected language without making
 * it a choice: a browser whose language changes later is followed until somebody picks one
 * (RD-1480-16).
 *
 * A language whose catalogues are not loaded yet is switched to once its chunk has arrived, so
 * the page never shows English for a moment in between; one already loaded switches at once.
 * English comes with it where `needsEnglishFirst` says so, and after it otherwise. A chunk that
 * cannot be fetched leaves the current language in place.
 *
 * Installed plugins ship their own translations, so the new language's plugin catalogue is
 * merged in the background; until it arrives, plugin strings fall back to English. Without a
 * session that merge is skipped rather than refused — the endpoint requires one.
 */
export async function setLocale(locale: AppLocale, { remember = true }: { remember?: boolean } = {}): Promise<void> {
  if (!isSupported(locale)) return
  requestedLocale = locale
  const first = needsEnglishFirst(locale) ? [...new Set([locale, 'en'])] : [locale]
  if (first.some(code => !loadedLocales.has(code))) {
    try {
      await Promise.all(first.map(loadLocaleMessages))
    } catch {
      // Offline or a stale deployment without that chunk: stay in the current language — at the
      // start that is English, which is fetched now if it was not.
      await loadLocaleMessages(currentLocale()).catch(() => undefined)
      return
    }
    if (requestedLocale !== locale) return
  }
  applyLocale(locale, remember)
  // The fallback layer of a complete language, after its first paint rather than before it.
  if (!loadedLocales.has('en')) void loadLocaleMessages('en').catch(() => undefined)
}

export function currentLocale(): AppLocale {
  return i18n.global.locale.value as AppLocale
}
