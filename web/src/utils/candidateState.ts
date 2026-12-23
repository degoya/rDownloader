/**
 * Which LinkGrabber states a link may be queued from.
 *
 * Mirrors `LinkCandidateState::ENQUEUEABLE` in `crates/rd-core/src/collector.rs`, which the
 * single-link endpoint and the package claim both derive from. Four places in this UI used to
 * carry their own slightly different copy of this list, and every one of them was missing at
 * least one state — which is how a package whose check had failed ended up with its "add to
 * downloader" button greyed out.
 */
export const ENQUEUEABLE_STATES = [
  'online',
  'duplicate',
  'offline',
  'unsupported',
  'error'
] as const

/**
 * `unresolvable` is not in the list: the address was reached and answered with a page, and
 * queueing it can only store somebody's error page under a file's name (RD-110-07).
 */
export function isEnqueueable(state: string): boolean {
  return (ENQUEUEABLE_STATES as readonly string[]).includes(state)
}

/**
 * Whether nobody could say if the file is there: no account and no hoster answered, or the
 * check came to no conclusion (RD-1640-02). The API calls it `unsupported`, the interface
 * "unknown". Apart from `offline`, where a hoster says the file is gone, and from `error`,
 * where a check failed.
 */
export function isUnknown(state: string): boolean {
  return state === 'unsupported'
}

/**
 * Whether "enqueue all" takes a package for this link's sake: online, or unknown while
 * something installed would download it. Mirrors `LinkCandidate::goes_unasked` in
 * `crates/rd-core/src/collector.rs`.
 */
export function goesUnasked(candidate: { state: string, error_code?: string | null }): boolean {
  return candidate.state === 'online'
    || (isUnknown(candidate.state) && candidate.error_code !== 'collector.check_no_source')
}
