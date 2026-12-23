import type { LinkCandidate } from '@/api/types'

/** What one link of the list adds to the spacing, so a check reads at most 500 links a second. */
const SPACING_PER_LINK_MS = 2

interface CheckSpacing {
  /** The links as a read just listed them. */
  listed: (links: readonly LinkCandidate[]) => void
  /** One link's event: its check came to an end, or the link is gone. */
  settled: (id: string) => void
  /** How far apart the reads of events are kept; 0 while nothing is being checked. */
  spacingMs: () => number
}

/**
 * How far apart the LinkGrabber's reads are kept while links are being checked (RD-1630-01).
 *
 * Every checked link raises an event of its own, and each read is the whole list: a thousand
 * links checked in a hundred seconds were read 334 times. The spacing grows with the list, up to
 * `maxMs`; below 150 links it is shorter than the event debounce and changes nothing. It ends
 * with the last link's event, so the finished check is shown at once.
 */
export function checkSpacing(maxMs: number): CheckSpacing {
  let open = new Set<string>()
  let length = 0
  return {
    listed: (links) => {
      open = new Set(links.filter(link => link.state === 'checking').map(link => link.id))
      length = links.length
    },
    settled: (id) => { open.delete(id) },
    spacingMs: () => open.size ? Math.min(length * SPACING_PER_LINK_MS, maxMs) : 0
  }
}
