// Records a site the person allowed in the popup, from the background.
//
// The permission prompt lies beside the popup, and Firefox closes the popup at a click beside it.
// Whatever the popup was to do after the answer then never runs: the browser had granted the site
// and nothing had recorded it. So the popup says first which site it asks for, without waiting,
// and the background records that one once the browser reports the grant. A popup that is still
// there records it as well; both write the same row.

import { loadSites, saveSites, siteGranted, sitePattern } from './files.js'
import { fromOwnPage } from './sender.js'

/** The `storage.session` key: the background may sleep while the prompt is open. */
const ASKED_KEY = 'fileSiteAsked'

/** How long an unanswered question counts; a popup that is gone cannot take it back. */
export const ASKED_MS = 5 * 60_000

export function createSiteConsent({ api, now = Date.now }) {
  // The message and the grant arrive as two events; the second waits for the first to be stored.
  let stored = Promise.resolve()

  const remember = (asked) => {
    stored = stored.catch(() => {}).then(() => api.storage.session.set({ [ASKED_KEY]: asked }))
    return stored
  }

  /** Only our own pages may name a site; a content script may not. */
  async function onMessage(request, sender) {
    if (!fromOwnPage(api.runtime, sender)) return { ok: false }
    const host = typeof request.host === 'string' && request.host ? request.host : null
    await remember(host ? { host, at: now() } : null)
    return { ok: true }
  }

  /**
   * The browser granted something. It is the asked site only when the grant names exactly that
   * site's pattern, which no other flow asks for, and everything a consent needs is held.
   */
  async function onAdded(added) {
    await stored.catch(() => {})
    const asked = (await api.storage.session.get({ [ASKED_KEY]: null }))?.[ASKED_KEY]
    if (!asked?.host || now() - asked.at > ASKED_MS) return
    if (!added?.origins?.includes(sitePattern(asked.host)) || !(await siteGranted(api, asked.host))) return
    await remember(null)
    const sites = await loadSites(api)
    if (!sites.includes(asked.host)) await saveSites(api, [...sites, asked.host])
  }

  return { onMessage, onAdded }
}
