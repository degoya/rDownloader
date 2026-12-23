import { describe, expect, it } from 'vitest'

import { ENQUEUEABLE_STATES, goesUnasked, isEnqueueable, isUnknown } from './candidateState'

describe('candidate states', () => {
  it('refuses only the links the service is working on', () => {
    for (const state of ['online', 'duplicate', 'offline', 'unsupported', 'error']) {
      expect(isEnqueueable(state), state).toBe(true)
    }
    for (const state of ['resolving', 'checking', 'enqueued']) {
      expect(isEnqueueable(state), state).toBe(false)
    }
  })

  // The reported case: a hoster account whose sign-in failed left every link of the batch in
  // `error`, and the package could not be added to the downloader at all.
  it('treats a failed check no worse than a confirmed offline file', () => {
    expect(isEnqueueable('error')).toBe(isEnqueueable('offline'))
  })

  // RD-1640-02: three different statements, so three different looks.
  it('keeps "nobody knows" apart from "is gone" and from a failed check', () => {
    expect(isUnknown('unsupported')).toBe(true)
    for (const state of ['error', 'offline', 'unresolvable']) expect(isUnknown(state), state).toBe(false)
  })

  it('takes online and unknown links along unasked, but none that nothing here downloads', () => {
    expect(goesUnasked({ state: 'online' })).toBe(true)
    expect(goesUnasked({ state: 'unsupported', error_code: 'collector.check_not_possible' })).toBe(true)
    expect(goesUnasked({ state: 'unsupported', error_code: 'collector.check_interrupted' })).toBe(true)
    expect(goesUnasked({ state: 'unsupported', error_code: 'collector.check_no_source' })).toBe(false)
    for (const state of ['error', 'offline', 'unresolvable', 'checking']) expect(goesUnasked({ state }), state).toBe(false)
  })

  // RD-110-07: the address answered with a page. That is a conclusion, not a gap.
  it('never offers a page that is not a file to the downloader', () => {
    expect(isEnqueueable('unresolvable')).toBe(false)
    expect(ENQUEUEABLE_STATES).not.toContain('unresolvable')
  })

  it('lists every enqueueable state exactly once', () => {
    expect(new Set(ENQUEUEABLE_STATES).size).toBe(ENQUEUEABLE_STATES.length)
  })
})
