// Click'n'Load's notices (RD-1680-09): the first of a kind at once, more of the same shortly after
// in one notice with their number, and no kind or site in another's.

import assert from 'node:assert/strict'
import { test } from 'node:test'

import { createClickAndLoad } from '../src/cnl-handover.js'
import { SITES_KEY, sitePattern } from '../src/files.js'

import { fakeBrowser, loadIn } from './fake-browser.mjs'

const CONFIG = { server: 'http://127.0.0.1:8710', token: 'capture-token', clickAndLoad: true }
const HOST = 'hoster.test'
const OTHER = 'other.test'

/** Not the mocked `setTimeout`: lets what a request or a timer started run to its end. */
async function settle() {
  for (let turn = 0; turn < 20; turn += 1) await new Promise((resolve) => setImmediate(resolve))
}

const links = (count) => ({ ok: true, status: 201, json: async () => ({ candidates: Array.from({ length: count }, () => ({})) }) })
const refused = (code) => ({ ok: false, status: 400, json: async () => ({ code, error: 'refused' }) })
const waiting = (entries) => ({ ok: false, status: 409, json: async () => ({ code: 'site_rules.pick_waiting', error: 'pick', params: { entries } }) })

/** Two allowed sites and a clock the test moves. A notice is `[text, the id it replaces]`. */
function setup(t) {
  t.mock.timers.enable({ apis: ['setTimeout', 'Date'], now: 1_000_000 })
  const { api } = fakeBrowser('firefox', { local: { [SITES_KEY]: [HOST, OTHER] }, grants: [HOST, OTHER].map(sitePattern) })
  const notices = []
  let answer = links(2)
  const clickAndLoad = createClickAndLoad({
    api,
    loadConfig: async () => CONFIG,
    message: (key, substitutions) => (substitutions ? `${key}:${substitutions.join(',')}` : key),
    notify: async (body, id) => {
      notices.push([body, id])
      return id ?? `n${notices.length}`
    },
    blocking: true,
    probe: async () => false,
    fetchImpl: async () => answer
  })
  return {
    notices,
    async send(result = links(2), { host = HOST, fields = { urls: ['https://a.test/x'] } } = {}) {
      answer = result
      await clickAndLoad.onBeforeRequest({
        url: 'http://127.0.0.1:9666/flash/add',
        method: 'POST',
        originUrl: `https://${host}/folder/1`,
        requestBody: { formData: fields }
      })
      await settle()
    },
    async pass(ms) {
      t.mock.timers.tick(ms)
      await settle()
    }
  }
}

test('one package is told at once, and nothing follows', async (t) => {
  const { notices, send, pass } = setup(t)
  await send(links(3))
  assert.deepEqual(notices, [['cnlSent:3', undefined]])
  await pass(120_000)
  assert.equal(notices.length, 1)
  // The next one is a notice of its own again, beside the first.
  await send(links(1))
  assert.deepEqual(notices[1], ['cnlSent:1', undefined])
})

test('more packages shortly after become one notice in the first one\'s place, with every package and link', async (t) => {
  const { notices, send, pass } = setup(t)
  for (const count of [1, 2, 3, 4]) {
    await send(links(count))
    await pass(1_000)
  }
  assert.deepEqual(notices, [['cnlSent:1', undefined]])
  await pass(10_000)
  assert.deepEqual(notices.slice(1), [['cnlSentMany:4,10', 'n1']])
  await pass(120_000)
  assert.equal(notices.length, 2)
})

// RD-1730-04: a page that sends many packages does not repeat the notice for each of them.
test('links that may not start by themselves are told once and then counted', async (t) => {
  const { notices, send, pass } = setup(t)
  const withheld = { ok: true, status: 201, json: async () => ({ candidates: [{}, {}], start_withheld: true }) }
  for (let round = 0; round < 3; round += 1) await send(withheld)
  assert.deepEqual(notices, [['cnlStartWithheld:2', undefined]])
  await pass(10_000)
  assert.deepEqual(notices.slice(1), [['cnlStartWithheldMany:3,6', 'n1']])
})

test('links that start by themselves are told so, one package and many', async (t) => {
  const { notices, send, pass } = setup(t)
  const starting = { ok: true, status: 201, json: async () => ({ candidates: [{}, {}], start_withheld: false, starts_when_online: true }) }
  for (let round = 0; round < 3; round += 1) await send(starting)
  await send(links(2))
  assert.deepEqual(notices, [['cnlStarting:2', undefined], ['cnlSent:2', undefined]])
  await pass(10_000)
  assert.deepEqual(notices.slice(2), [['cnlStartingMany:3,6', 'n1']])
})

test('packages taken, refused and waiting for a choice each have their own notice and number', async (t) => {
  const { notices, send, pass } = setup(t)
  for (let round = 0; round < 3; round += 1) {
    await send(links(2))
    await send(refused('cnl.jk_refused'))
    await send(undefined, { fields: { package: ['Empty'] } })
    await send(waiting(5))
  }
  assert.deepEqual(notices.map(([body]) => body), ['cnlSent:2', 'cnlFailed:cnlJkRefused', 'cnlFailed:cnlNoLinks', 'pickWaiting:5'])
  await pass(10_000)
  assert.deepEqual(notices.slice(4), [
    ['cnlSentMany:3,6', 'n1'],
    ['cnlFailedMany:3,cnlJkRefused', 'n2'],
    ['cnlFailedMany:3,cnlNoLinks', 'n3'],
    ['pickWaitingMany:3,15', 'n4']
  ])
})

test('each site has its own notice', async (t) => {
  const { notices, send, pass } = setup(t)
  for (let round = 0; round < 2; round += 1) {
    await send(links(1))
    await send(links(4), { host: OTHER })
  }
  assert.deepEqual(notices, [['cnlSent:1', undefined], ['cnlSent:4', undefined]])
  await pass(10_000)
  assert.deepEqual(notices.slice(2), [['cnlSentMany:2,2', 'n1'], ['cnlSentMany:2,8', 'n2']])
})

test('a page that goes on and on is told of once a minute, and every package is counted', async (t) => {
  const { notices, send, pass } = setup(t)
  for (let count = 0; count < 90; count += 1) {
    await send(links(1))
    await pass(2_000)
  }
  await pass(10_000)
  assert.deepEqual(notices, [['cnlSent:1', undefined], ['cnlSentMany:31,31', 'n1'], ['cnlSentMany:61,61', 'n1'], ['cnlSentMany:90,90', 'n1']])
})

test('packages past the pace are counted too', async (t) => {
  const { notices, send, pass } = setup(t)
  for (let count = 0; count < 40; count += 1) await send(links(1))
  assert.deepEqual(notices, [['cnlSent:1', undefined], ['cnlFailed:cnlRateLimited', undefined]])
  await pass(10_000)
  assert.deepEqual(notices.slice(2), [['cnlSentMany:30,30', 'n1'], ['cnlFailedMany:10,cnlRateLimited', 'n2']])
})

for (const target of ['firefox', 'chrome']) {
  test(`${target}: the browser's notice is replaced, in words that count`, async (t) => {
    t.mock.timers.enable({ apis: ['Date'], now: 1_000_000 })
    const respond = async (url) => (url.includes(':9666') ? null : links(2))
    const browser = fakeBrowser(target, { local: { ...CONFIG, [SITES_KEY]: [HOST] }, grants: [sitePattern(HOST)], respond })
    await loadIn(browser, 'background.js')
    browser.fire('runtime.onInstalled')
    await new Promise((resolve) => setTimeout(resolve, 50))
    // From here on the notice's wait is the only long timer; it is run by hand.
    const real = globalThis.setTimeout
    const waits = []
    globalThis.setTimeout = (callback, delay, ...args) => (delay === 10_000 ? waits.push(callback) : real(callback, delay, ...args))
    t.after(() => { globalThis.setTimeout = real })
    const from = target === 'firefox' ? { originUrl: `https://${HOST}/1` } : { initiator: `https://${HOST}` }
    for (let index = 0; index < 3; index += 1) {
      await browser.webRequest('onBeforeRequest', {
        url: 'http://127.0.0.1:9666/flash/add', method: 'POST', type: 'sub_frame', ...from,
        requestBody: { formData: { urls: ['https://a.test/x'] } }
      })
      await new Promise((resolve) => real(resolve, 20))
    }
    assert.deepEqual(browser.notices(), [browser.text('cnlSent', ['2'])])
    waits.at(-1)?.()
    await new Promise((resolve) => real(resolve, 20))
    assert.deepEqual(browser.notices().slice(1), [browser.text('cnlSentMany', ['3', '6'])])
    assert.deepEqual(browser.calls.filter(([name]) => name === 'replaced'), [['replaced', 'n1']])
  })
}
