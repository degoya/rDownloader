import { i18n } from '@/i18n'
import { translateServerMessage } from '@/i18n/server'

/** What a failed poll shows: a sentence in the chosen language, and the service's own words. */
export interface PollError {
  text: string
  /** The stored text where no catalogue knows it as a code; `null` once the sentence says it all. */
  detail: string | null
}

/**
 * Reads the error a subscription, a channel or a recording stored (RD-1650-24). It is a stable
 * code where the run reports one, such as a batch file Windows refused to start with the arguments
 * it was given (RD-150-08), and otherwise the English text of the tool or the server that failed.
 */
export function pollError(value: string): PollError {
  const { t, te } = i18n.global
  const key = `server.codes.${value}`
  if (te(key) || te(key, 'en' as never)) {
    return { text: translateServerMessage({ code: value, message: value }), detail: null }
  }
  return { text: t('common.errors.poll_failed'), detail: value }
}

/** The same in one string, for a notice that takes no second element. */
export function pollErrorLine(value: string): string {
  const { text, detail } = pollError(value)
  return detail === null ? text : `${text} ${i18n.global.t('common.errors.raw_detail', { detail })}`
}
