// What the person is told about Click'n'Load's packages (RD-1680-09).
//
// The first of a kind is told at once, in its own words. Further ones of the same kind from the
// same site are counted, and one notice with their number takes the first one's place: when
// nothing more came for `NOTICE_QUIET_MS`, or after `NOTICE_REPEAT_MS` while they keep coming. The
// kinds — taken, starting by themselves, taken but not allowed to start, waiting for a choice,
// refused for one reason — and the sites are counted apart, so none stands in another's notice.
//
// The counts live in memory. Both browsers let an idle background run about 30 seconds after its
// last event, longer than the wait here. One stopped before that says nothing more: the first
// notice stays, and the packages are in the LinkGrabber all the same.

/** How long after the last package of a kind their number is told. */
export const NOTICE_QUIET_MS = 10_000

/** How often the number is told while packages keep coming. */
export const NOTICE_REPEAT_MS = 60_000

/** The message for several, by the message for one: `$1` packages, `$2` their links or the reason. */
const SEVERAL = { cnlSent: 'cnlSentMany', cnlStartWithheld: 'cnlStartWithheldMany', cnlStarting: 'cnlStartingMany', pickWaiting: 'pickWaitingMany', cnlFailed: 'cnlFailedMany' }

/**
 * `notify(text, id)` shows a notice and answers its id; with an id it replaces that notice.
 * The returned `tell(site, outcome)` takes what `handoverOutcome` answers.
 */
export function createCnlNotices({ message, notify, now = Date.now }) {
  /** The notices still being counted, by site and kind; each goes once it is quiet. */
  const open = new Map()

  async function show(entry) {
    entry.told = entry.packages
    entry.toldAt = now()
    const key = SEVERAL[entry.key]
    const text = message(key, [String(entry.packages), entry.reason ?? String(entry.items)])
    entry.notice = await notify(text, await entry.notice)
  }

  function quiet(id, entry) {
    open.delete(id)
    if (entry.packages === entry.told) return
    show(entry).catch((error) => {
      console.error("rdownloader: a Click'n'Load notice failed", error)
    })
  }

  return async function tell(site, outcome) {
    const failed = outcome.key === 'cnlFailed'
    const reason = failed ? (outcome.reasonKey ? message(outcome.reasonKey) : outcome.reason) : null
    const items = failed ? 0 : Number(outcome.substitutions[0])
    const id = JSON.stringify([site, outcome.key, reason])
    const known = open.get(id)
    const entry = known ?? { key: outcome.key, reason, packages: 0, items: 0, told: 1, toldAt: now(), notice: null, timer: null }
    entry.packages += 1
    entry.items += items
    clearTimeout(entry.timer)
    entry.timer = setTimeout(() => quiet(id, entry), NOTICE_QUIET_MS)
    if (!known) {
      open.set(id, entry)
      entry.notice = notify(message(outcome.key, failed ? [reason] : outcome.substitutions))
      await entry.notice
    } else if (now() - entry.toldAt >= NOTICE_REPEAT_MS) {
      await show(entry)
    }
  }
}
