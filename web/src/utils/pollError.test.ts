/** RD-1650-24: a stored poll error reads in the chosen language, whatever was stored. */
import { afterEach, beforeAll, describe, expect, it } from 'vitest'

import { i18n, loadLocaleMessages } from '@/i18n'
import de from '@/locales/de/common.json'
import deServer from '@/locales/de/server.json'
import en from '@/locales/en/common.json'

import { pollError, pollErrorLine } from './pollError'

const CODE = 'script.batch_arguments_refused'
const RAW = 'yt-dlp exited with status 1: Unable to download webpage'

describe('pollError', () => {
  beforeAll(() => loadLocaleMessages('de'))
  afterEach(() => { i18n.global.locale.value = 'en' })

  it('translates a known code and leaves no detail', () => {
    i18n.global.locale.value = 'de'
    expect(pollError(CODE)).toEqual({ text: deServer.codes[CODE], detail: null })
    expect(pollErrorLine(CODE)).toBe(deServer.codes[CODE])
  })

  it('says a general sentence for anything else and keeps the raw text', () => {
    expect(pollError(RAW)).toEqual({ text: en.errors.poll_failed, detail: RAW })
    i18n.global.locale.value = 'de'
    expect(pollError(RAW)).toEqual({ text: de.errors.poll_failed, detail: RAW })
    expect(pollErrorLine(RAW)).toBe(`${de.errors.poll_failed} Meldung: „${RAW}“`)
  })
})
