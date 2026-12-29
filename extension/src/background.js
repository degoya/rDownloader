import { createAfterGrant } from './after-grant.js'
import { PICK_WAITING, ping, submitCapture, submitLinks } from './api.js'
import { api, loadConfig, message, openSendFilePage } from './browser.js'
import { MESSAGE_TYPES as CAPTCHA_MESSAGES, POLL_ALARM, createCaptchaAnswerer } from './captcha.js'
import { cnlUrlPatterns } from './cnl.js'
import { createClickAndLoad } from './cnl-handover.js'
import { createInterceptor } from './downloads.js'
import { FILTERED_TYPES, SITES_KEY, SITE_MESSAGE, createFileHandover } from './files.js'
import { MESSAGE_TYPES as HANDOVER_MESSAGES, createHandover } from './handover.js'
import { PAGE_FILE_MESSAGE, createPageFiles } from './page-files.js'
import { fromOwnPage } from './sender.js'
import { createSessionSharer } from './session.js'
import { createSiteConsent } from './site-consent.js'

// The capture token lies in `storage.local`, and allowed sites run content scripts of ours
// (`page-files.js`): those read no setting, so the area is closed to them. Chrome's call, made on
// every start because a browser that forgets it would answer the renderer again (RD-1480-03).
dispatch('storage.setAccessLevel', () => api.storage.local.setAccessLevel?.({ accessLevel: 'TRUSTED_CONTEXTS' }))

const MENU_LINK = 'rdownloader-link'
const MENU_PAGE = 'rdownloader-page'
const MENU_SELECTION = 'rdownloader-selection'
// "Download with rDownloader" beside each of the three (RD-1540-04): the same hand-over, queued
// once checked.
const MENU_LINK_DOWNLOAD = 'rdownloader-link-download'
const MENU_PAGE_DOWNLOAD = 'rdownloader-page-download'
const MENU_SELECTION_DOWNLOAD = 'rdownloader-selection-download'
const MENU_SESSION = 'rdownloader-session'
const MENU_FILE = 'rdownloader-file'

function createMenus() {
  api.contextMenus.removeAll(() => {
    api.contextMenus.create({ id: MENU_LINK, title: message('menuLink'), contexts: ['link'] })
    api.contextMenus.create({ id: MENU_LINK_DOWNLOAD, title: message('menuLinkDownload'), contexts: ['link'] })
    api.contextMenus.create({ id: MENU_PAGE, title: message('menuPage'), contexts: ['page'] })
    api.contextMenus.create({ id: MENU_PAGE_DOWNLOAD, title: message('menuPageDownload'), contexts: ['page'] })
    api.contextMenus.create({ id: MENU_SELECTION, title: message('menuSelection'), contexts: ['selection'] })
    api.contextMenus.create({ id: MENU_SELECTION_DOWNLOAD, title: message('menuSelectionDownload'), contexts: ['selection'] })
    // Sharing a session is a deliberate act on the page the user is looking at; the
    // permission prompt the browser shows needs this click as its user gesture.
    api.contextMenus.create({ id: MENU_SESSION, title: message('menuSession'), contexts: ['page'] })
    // Local files, on any page and on the toolbar button (RD-1260-11).
    api.contextMenus.create({ id: MENU_FILE, title: message('menuSendFile'), contexts: ['page', 'action'] })
  })
}

api.runtime.onInstalled.addListener(createMenus)
api.runtime.onStartup?.addListener(createMenus)

/** Shows a notice and answers its id. With the `id` of an earlier one it takes that one's place. */
async function notify(title, body, id) {
  const options = {
    type: 'basic',
    iconUrl: api.runtime.getURL('icons/icon128.png'),
    title,
    message: body
  }
  try {
    return await (id ? api.notifications.create(id, options) : api.notifications.create(options))
  } catch {
    // notifications may be unavailable; the badge still reflects the outcome
    return null
  }
}

/**
 * Hands a listener's promise off without letting a throw disappear.
 *
 * Every dispatch here used to be a bare `void p`. A throw inside any of them became an unhandled
 * rejection in the service-worker log, with nothing naming which handler it came from, and in
 * the notification chain it also swallowed the fallback (RD-109-24).
 */
export function dispatch(where, work) {
  Promise.resolve()
    .then(work)
    .catch((error) => {
      console.error(`rdownloader: ${where} failed`, error)
    })
}

/**
 * Offers a notification to each possible owner in turn, until one claims it.
 *
 * A throw from the first owner used to swallow the second: the click on "keep in browser" then
 * did nothing at all, because the captcha side had rejected before the fallback was reached
 * (RD-109-24). A broken owner is logged and the next one is still asked.
 */
export async function offerNotification(notificationId, owners) {
  for (const owner of owners) {
    try {
      if (await owner(notificationId)) return true
    } catch (error) {
      console.error('rdownloader: a notification owner failed', error)
    }
  }
  return false
}

/**
 * Hands links to the service and answers how it went: `{ ok, status, code, message, links }`,
 * with `entries` for a page whose releases wait for a choice, `code` `unconfigured` without a
 * token. A failure is never answered as a success: the popup used to be told `{ ok: true }`
 * whatever happened, and said "sent" beside a desktop notice saying "sending failed" (RD-1270-05).
 *
 * `announce` raises the desktop notification. The popup shows the outcome in its own status line
 * instead, so a hand-over from there is one notice, not two; the service leaves the intake to the
 * extension, so neither the web tab nor the desktop agent adds a third.
 *
 * `enqueue` is "Download with rDownloader" (RD-1540-04): the service queues the online links once
 * checked; a pairing without the right sends them to the LinkGrabber and says so.
 */
async function send({ text, packageName, sourceLabel, enqueue = false }, { announce = true } = {}) {
  const say = announce ? (body) => notify(message('extName'), body) : async () => null
  const config = await loadConfig()
  if (!config.token) {
    await captchas.setSendFailure(true)
    await say(message('notConfigured'))
    api.runtime.openOptionsPage()
    return { ok: false, status: 0, code: 'unconfigured', message: null, links: 0 }
  }
  const result = await submitLinks(config, { text, packageName, sourceLabel, enqueue })
  // The badge belongs to the captcha answerer, which composes this with the number of waiting
  // widgets. Painting it here cleared that number and left it cleared (RD-109-24).
  await captchas.setSendFailure(!result.ok)
  if (result.ok && result.code === PICK_WAITING) {
    await say(message('pickWaiting', [String(result.entries)]))
  } else if (result.queueRefused) {
    await say(message('sentQueueRefused'))
  } else if (result.queued) {
    await say(message('sentLinksQueued', [String(result.links)]))
  } else if (result.ok) {
    await say(message('sentLinks', [String(result.links)]))
  } else {
    const reason = result.status === 401 ? message('errorUnauthorized') : result.message
    await say(message('sendFailed', [reason]))
  }
  return result
}

api.contextMenus.onClicked.addListener((info, tab) => {
  const enqueue = [MENU_LINK_DOWNLOAD, MENU_PAGE_DOWNLOAD, MENU_SELECTION_DOWNLOAD].includes(info.menuItemId)
  if ((info.menuItemId === MENU_LINK || info.menuItemId === MENU_LINK_DOWNLOAD) && info.linkUrl) {
    dispatch('contextMenus.onClicked', () => send({ text: info.linkUrl, sourceLabel: 'Browser', enqueue }))
  } else if ((info.menuItemId === MENU_PAGE || info.menuItemId === MENU_PAGE_DOWNLOAD) && (info.pageUrl || tab?.url)) {
    dispatch('contextMenus.onClicked', () => send({ text: info.pageUrl || tab.url, packageName: tab?.title, sourceLabel: 'Browser', enqueue }))
  } else if ((info.menuItemId === MENU_SELECTION || info.menuItemId === MENU_SELECTION_DOWNLOAD) && info.selectionText) {
    dispatch('contextMenus.onClicked', () => send({ text: info.selectionText, sourceLabel: 'Browser', enqueue }))
  } else if (info.menuItemId === MENU_SESSION && (info.pageUrl || tab?.url)) {
    // Not inside `dispatch`, which runs its work a microtask later: the permission request has to
    // be made while the browser handles this click (RD-1480-01).
    const sharing = sessions.share(info.pageUrl || tab.url, { name: tab?.title })
    dispatch('contextMenus.onClicked', () => sharing)
  } else if (info.menuItemId === MENU_FILE) {
    dispatch('contextMenus.onClicked', () => openSendFilePage())
  }
})

const sessions = createSessionSharer({
  api,
  loadConfig,
  message,
  notify: (body) => notify(message('extName'), body)
})

// NZB, torrent and ZIP files and link containers from a site the person allowed (RD-130-16,
// RD-1260-11): the bytes Firefox copied, or the address with that host's cookies.
const files = createFileHandover({
  api,
  loadConfig,
  message,
  notify: (body) => notify(message('extName'), body),
  userAgent: globalThis.navigator?.userAgent ?? ''
})

// Files an allowed site builds in the page and downloads from a `blob:` address (RD-1460-02).
const siteConsent = createSiteConsent({ api })
const pageFiles = createPageFiles({
  api,
  loadConfig,
  message,
  notify: (body) => notify(message('extName'), body)
})

const interceptor = createInterceptor({
  api,
  loadConfig,
  submit: submitCapture,
  ping,
  message,
  userAgent: globalThis.navigator?.userAgent ?? '',
  ownExtensionId: api.runtime.id,
  // Whether this browser lets us watch requests at all. Without it "we watched and found
  // nothing" cannot be told from "we could not watch", and only the first may refuse a
  // download (RD-109-18).
  observing: Boolean(api.webRequest),
  files
})

// Widget captchas answered in this browser (RD-108-02). Polling runs on an alarm so a
// service-worker restart does not stop it; the tab map lives in session storage for the same
// reason. The popup only asks for the permission (the prompt needs its click); this side
// opens the hoster page, injects the reader, takes the token back and declines on a closed tab.
const afterGrant = createAfterGrant({ api })
const captchas = createCaptchaAnswerer({
  api,
  afterGrant,
  loadConfig,
  message,
  notify: (body) => notify(message('extName'), body)
})

// Sessions a person asked for at an account in the web interface (RD-120-45). Polled on the
// captcha alarm, which runs exactly while the extension is paired; the popup asks for consent.
const handovers = createHandover({
  api,
  afterGrant,
  loadConfig,
  message,
  notify: (body) => notify(message('extName'), body)
})

// Click'n'Load without the desktop agent (RD-1260-10), from the sites the person allowed. Firefox
// answers the page from a blocking listener, Chrome from session rules; the port is asked first,
// and a running agent keeps it.
const blocking = typeof api.webRequest?.filterResponseData === 'function'
const clickAndLoad = createClickAndLoad({
  api,
  loadConfig,
  message,
  notify: (body, id) => notify(message('extName'), body, id),
  blocking
})

api.runtime.onInstalled.addListener(() => dispatch('captchas.schedule', () => captchas.schedule()))
api.runtime.onStartup?.addListener(() => dispatch('captchas.schedule', () => captchas.schedule()))
api.alarms?.onAlarm?.addListener((alarm) => dispatch('captchas.onAlarm', () => captchas.onAlarm(alarm)))
api.alarms?.onAlarm?.addListener((alarm) =>
  dispatch('handovers.onAlarm', () => (alarm?.name === POLL_ALARM ? handovers.poll() : null)))
api.runtime.onInstalled.addListener(() => dispatch('clickAndLoad.schedule', () => clickAndLoad.schedule()))
api.runtime.onStartup?.addListener(() => dispatch('clickAndLoad.schedule', () => clickAndLoad.schedule()))
api.alarms?.onAlarm?.addListener((alarm) => dispatch('clickAndLoad.onAlarm', () => clickAndLoad.onAlarm(alarm)))
api.tabs?.onUpdated?.addListener((tabId, changeInfo) => dispatch('captchas.onTabUpdated', () => captchas.onTabUpdated(tabId, changeInfo)))
api.tabs?.onRemoved?.addListener((tabId) => dispatch('captchas.onTabRemoved', () => captchas.onTabRemoved(tabId)))
// Pairing or unpairing in the options page starts or stops the polling.
api.runtime.onInstalled.addListener(() => dispatch('pageFiles.sync', () => pageFiles.sync()))
api.runtime.onStartup?.addListener(() => dispatch('pageFiles.sync', () => pageFiles.sync()))
// What the popup asked a grant for goes on from here: the browser may have closed it under the prompt.
api.permissions?.onAdded?.addListener((added) => {
  dispatch('siteConsent.onAdded', () => siteConsent.onAdded(added))
  dispatch('afterGrant.onAdded', () => afterGrant.onAdded(added))
})
// A grant taken back in the browser's own settings ends the page scripts there as well.
api.permissions?.onRemoved?.addListener(() => dispatch('pageFiles.sync', () => pageFiles.sync()))
api.storage?.onChanged?.addListener((changes, area) => {
  if (area === 'local' && changes.token) dispatch('captchas.schedule', () => captchas.schedule())
  if (area === 'local' && changes[SITES_KEY]) dispatch('pageFiles.sync', () => pageFiles.sync())
  dispatch('clickAndLoad.onStorageChanged', () => clickAndLoad.onStorageChanged(changes, area))
})

api.downloads?.onCreated.addListener((item) => dispatch('interceptor.onDownloadCreated', () => interceptor.onDownloadCreated(item)))
api.notifications?.onButtonClicked?.addListener((id, index) =>
  dispatch('interceptor.onNotificationButtonClicked', () => interceptor.onNotificationButtonClicked(id, index)))
// A notification belongs either to a waiting captcha or to a paused download; the captcha side
// is asked first and says whether it was its own.
api.notifications?.onClicked?.addListener((id) =>
  dispatch('notifications.onClicked', () =>
    offerNotification(id, [
      (notificationId) => captchas.onNotificationClicked(notificationId),
      (notificationId) => handovers.onNotificationClicked(notificationId),
      (notificationId) => interceptor.onNotificationClicked(notificationId)
    ])))

const REQUEST_FILTER = { urls: ['<all_urls>'], types: ['main_frame', 'sub_frame', 'xmlhttprequest', 'other'] }

/** Registers a webRequest listener, retrying without `extraHeaders` where it is unsupported (Firefox). */
function addRequestListener(event, handler, extraInfoSpec) {
  try {
    event.addListener(handler, REQUEST_FILTER, [...extraInfoSpec, 'extraHeaders'])
  } catch {
    event.addListener(handler, REQUEST_FILTER, extraInfoSpec)
  }
}

// These three listeners only observe: which method a request used, which of a small
// allowlist of headers it carried, and the Content-Disposition the server answered with. None of
// them asks for `requestBody` — the POST-body path was removed with RD-109-20, because no part of
// this extension ever requested the broad host access it needed, so in a default install it never
// once ran. A download the page started with a POST is kept by the browser and explained instead
// of being replayed as a GET. The one listener that reads a body is Click'n'Load's below, and it
// sees nothing but requests to the agent's two addresses (in Firefox: to its paths there).
if (api.webRequest) {
  addRequestListener(api.webRequest.onSendHeaders, interceptor.onSendHeaders, ['requestHeaders'])
  addRequestListener(api.webRequest.onHeadersReceived, interceptor.onHeadersReceived, ['responseHeaders'])
  // `extraHeaders` is not valid for onBeforeRequest, so this one is registered directly.
  api.webRequest.onBeforeRequest.addListener(interceptor.onBeforeRequest, REQUEST_FILTER)
}

// Click'n'Load's form fields, from requests to the agent's port only: Chrome's filter names it,
// Firefox's the agent's paths, and `cnlRoute` checks the port of either. Registered after the
// interceptor's, and never with `<all_urls>`.
if (api.webRequest && blocking) {
  try {
    api.webRequest.onBeforeRequest.addListener(clickAndLoad.onBeforeRequest, { urls: cnlUrlPatterns({ ports: false }) }, ['blocking', 'requestBody'])
  } catch (error) {
    console.error("rdownloader: Click'n'Load without the agent is unavailable", error)
  }
} else if (api.webRequest) {
  const observeClickAndLoad = (details) => dispatch('clickAndLoad.onBeforeRequest', () => clickAndLoad.onBeforeRequest(details))
  api.webRequest.onBeforeRequest.addListener(observeClickAndLoad, { urls: cnlUrlPatterns() }, ['requestBody'])
}

// The other blocking listener, and only where `filterResponseData` exists (Firefox, which the build
// grants `webRequestBlocking` and `webRequestFilterResponse`). It answers every response at once
// except an NZB, torrent, ZIP or container navigation from an allowed site, which waits only until the copy
// is in place (RD-130-16). Chrome has no such API and never registers it.
// A browser that refuses `blocking` throws here; that costs the copy, never the listeners below.
if (typeof api.webRequest?.filterResponseData === 'function') {
  try {
    api.webRequest.onHeadersReceived.addListener(
      files.onHeadersReceived,
      { urls: ['<all_urls>'], types: FILTERED_TYPES },
      ['blocking', 'responseHeaders']
    )
  } catch (error) {
    console.error('rdownloader: the response copy is unavailable', error)
  }
}

api.runtime.onMessage.addListener((request, sender, sendResponse) => {
  if (request?.type === 'rdownloader:send') {
    // Only the popup sends links; a content script or another extension must not be able to
    // push links into the service under this extension's token.
    if (!fromOwnPage(api.runtime, sender)) return false
    send({ text: request.text, packageName: request.packageName, sourceLabel: request.sourceLabel ?? 'Browser' }, { announce: false })
      .then((result) => sendResponse(result))
      .catch((error) => sendResponse({ ok: false, code: 'error', message: String(error) }))
    return true
  }
  // The popup announces a grant, asks for the tab, polls and declines here, because it may be
  // gone the moment the tab becomes active; the hoster tab sends the token here for the same
  // reason. Declining used to be a branch of its own that skipped the sender check the other
  // messages get; it goes through the one handler now (RD-109-23).
  if (CAPTCHA_MESSAGES.includes(request?.type)) {
    captchas.onMessage(request, sender)
      .then((result) => sendResponse(result))
      .catch((error) => sendResponse({ ok: false, message: String(error) }))
    return true
  }
  // A file an allowed page built itself, from the relay in that page (RD-1460-02). The handler
  // checks the sender and the site itself.
  if (request?.type === PAGE_FILE_MESSAGE) {
    pageFiles.onMessage(request, sender)
      .then((result) => sendResponse(result))
      .catch(() => sendResponse({ taken: false }))
    return true
  }
  if (request?.type === SITE_MESSAGE) {
    siteConsent.onMessage(request, sender)
      .then((result) => sendResponse(result))
      .catch(() => sendResponse({ ok: false }))
    return true
  }
  // The popup's consent, delivery, decline and listing of session handovers (RD-120-45). The
  // handler checks the sender itself: only our own pages get an answer.
  if (HANDOVER_MESSAGES.includes(request?.type)) {
    handovers.onMessage(request, sender)
      .then((result) => sendResponse(result))
      .catch((error) => sendResponse({ ok: false, message: String(error) }))
    return true
  }
  return false
})
