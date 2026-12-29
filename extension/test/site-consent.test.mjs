// Allowing a site from the popup while the browser shuts that popup under its own prompt.
//
// Firefox closes the popup when the person clicks beside it, and its permission prompt lies beside
// it. What the popup meant to do after the answer never runs, so the site was granted and not
// recorded: Click'n'Load and the file hand-over stayed off until a second click. The background
// records it now, and only what the popup asked for.

import assert from 'node:assert/strict'
import { test } from 'node:test'

import { SITES_KEY, sitePattern } from '../src/files.js'

import { fakeBrowser, loadIn, settle } from './fake-browser.mjs'

const HOST = 'hoster.test'
const PAGE = `https://${HOST}/folder/1`
const PAIRED = { server: 'http://127.0.0.1:8710', token: 'capture-token' }

async function allow(target, options = {}) {
  const browser = fakeBrowser(target, { local: PAIRED, ...options })
  await loadIn(browser, 'background.js')
  const { allowSite } = await loadIn(browser, 'files.js')
  let result
  void browser.gesture(() => allowSite(browser.api, PAGE)).then((said) => { result = said })
  await settle()
  return { browser, result: () => result }
}

for (const target of ['firefox', 'chrome']) {
  test(`${target}: a site is recorded although the popup closed under the prompt`, async () => {
    const { browser, result } = await allow(target, { closes: true })
    const registered = browser.listeners.length
    browser.fire('permissions.onAdded', { permissions: ['cookies'], origins: [sitePattern(HOST)] })
    await settle()
    assert.equal(browser.listeners.length, registered, 'a grant registers no listener')
    assert.equal(result(), undefined, 'the popup never heard the answer')
    assert.deepEqual(browser.stored[SITES_KEY], [HOST])
  })

  test(`${target}: a popup that stays open records the site once`, async () => {
    const { browser, result } = await allow(target)
    assert.deepEqual(result(), { ok: true, code: null, host: HOST })
    assert.deepEqual(browser.stored[SITES_KEY], [HOST])
  })

  test(`${target}: a declined site is not recorded by a later grant`, async () => {
    const { browser } = await allow(target, { answer: () => false })
    browser.fire('permissions.onAdded', { permissions: ['cookies'], origins: [sitePattern(HOST)] })
    await settle()
    assert.ok(!browser.stored[SITES_KEY]?.length)
  })

  test(`${target}: a grant nobody asked for in the popup records no site`, async () => {
    const browser = fakeBrowser(target, { local: PAIRED, grants: ['cookies', 'authenticationInfo', sitePattern(HOST)] })
    await loadIn(browser, 'background.js')
    browser.fire('permissions.onAdded', { permissions: ['cookies'], origins: [sitePattern(HOST)] })
    await settle()
    assert.ok(!browser.stored[SITES_KEY]?.length)
  })

  test(`${target}: only a page of the extension can say which site was asked for`, async () => {
    const browser = fakeBrowser(target, { local: PAIRED, grants: ['cookies', 'authenticationInfo', sitePattern(HOST)] })
    await loadIn(browser, 'background.js')
    await browser.deliver({ type: 'rdownloader:site-asked', host: HOST }, { id: 'self', tab: { id: 3 }, url: PAGE })
    browser.fire('permissions.onAdded', { permissions: ['cookies'], origins: [sitePattern(HOST)] })
    await settle()
    assert.ok(!browser.stored[SITES_KEY]?.length)
  })
}

test('a question left open for longer than its time counts no more', async () => {
  const browser = fakeBrowser('firefox', { local: PAIRED, grants: ['cookies', 'authenticationInfo', sitePattern(HOST)] })
  const { ASKED_MS, createSiteConsent } = await loadIn(browser, 'site-consent.js')
  let now = 1_000
  const consent = createSiteConsent({ api: browser.api, now: () => now })
  const grant = { permissions: ['cookies'], origins: [sitePattern(HOST)] }
  await consent.onMessage({ host: HOST }, { id: 'self' })
  now += ASKED_MS + 1
  await consent.onAdded(grant)
  assert.ok(!browser.stored[SITES_KEY]?.length)
  await consent.onMessage({ host: HOST }, { id: 'self' })
  await consent.onAdded({ permissions: ['cookies'], origins: [`*://*.${HOST}/*`] })
  assert.ok(!browser.stored[SITES_KEY]?.length, 'a session share asks for another pattern')
  await consent.onAdded(grant)
  assert.deepEqual(browser.stored[SITES_KEY], [HOST])
})
