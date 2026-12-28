import type { RestoreProblem } from '@/api/types'
import { translateServerMessage } from '@/i18n/server'

/** A finding of a restore, or something the backup left out, in the reader's language. */
export function restoreProblemText(problem: Pick<RestoreProblem, 'code' | 'count'>): string {
  return translateServerMessage({
    code: problem.code,
    message: problem.code,
    params: { count: String(problem.count) }
  })
}
