// The popup's session hand-over and its captcha page go on when the browser shuts the popup under
// its own permission prompt (RD-1740-03).
//
// Firefox closes the popup at the click on the prompt. The step that follows the answer was the
// popup's, so nothing was sent and nothing opened until a second click. The background does it now,
// once, and only for the question that was asked last.

import assert from 'node:assert/strict'
import { test } from 'node:test'

import { fakeBrowser, loadIn, settle } from './fake-browser.mjs'

const HOST = 'hoster.test'
const ORIGIN = `https://${HOST}/*`
const PAIRED = { server: 'http://127.0.0.1:8710', token: 'capture-token' }
const SESSION = { id: 'ses-1', provider_name: 'Hoster', account_label: 'Main', scope: `https://${HOST}/`, host: HOST }
const CAPTCHA = { id: 'cap-1', kind: 'turnstile', page_url: `https://${HOST}/login`, site_key: 'x' }
const COOKIES = [{ name: 'login', value: 'v', domain: HOST, path: '/', secure: true }]

const json = (value) => new Response(JSON.stringify(value), { status: 200, headers: { 'content-type': 'application/json' } })

/** The background, the popup's half of `module`, and what reached the service. */
async function start(target, { waiting = [SESSION], captchas = [CAPTCHA], ...options } = {}) {
  const sent = []
  const respond = (url, init) => {
    const path = new URL(url).pathname
    if (init?.method === 'POST') sent.push(path)
    if (path.endsWith('/capture/captchas')) return json(captchas)
    if (path.endsWith('/capture/browser-sessions')) return json(waiting)
    return json({ code: 'ok' })
  }
  const browser = fakeBrowser(target, { local: PAIRED, cookies: COOKIES, respond, keys: true, ...options })
  await loadIn(browser, 'background.js')
  await settle()
  const shared = { api: browser.api, loadConfig: async () => PAIRED, message: (key) => key, notify: async () => null }
  const { createHandover } = await loadIn(browser, 'handover.js')
  const { createCaptchaAnswerer } = await loadIn(browser, 'captcha.js')
  const handovers = createHandover(shared)
  const answerer = createCaptchaAnswerer(shared)
  const click = async (work) => {
    let result
    void browser.gesture(work).then((said) => { result = said })
    await settle()
    return result
  }
  return {
    browser,
    allow: () => click(() => handovers.consent(SESSION)),
    open: () => click(() => answerer.open(CAPTCHA)),
    delivered: () => sent.filter((path) => path.endsWith('/browser-sessions/ses-1')).length,
    tabs: () => browser.calls.filter(([name]) => name === 'createTab').length,
    reads: () => browser.calls.filter(([name]) => name === 'getAll').length,
    notices: () => browser.calls.filter(([name]) => name === 'notify').map(([, text]) => text)
  }
}

const granted = { permissions: ['cookies'], origins: [ORIGIN] }

for (const target of ['firefox', 'chrome']) {
  test(`${target}: the session is handed over although the popup closed under the prompt`, async () => {
    const flow = await start(target, { closes: true })
    assert.equal(await flow.allow(), undefined, 'the popup never heard the answer')
    assert.equal(flow.delivered(), 1)
    assert.ok(flow.notices().includes(`handoverDone:${HOST}`))
    flow.browser.fire('permissions.onAdded', granted)
    await settle()
    assert.equal(flow.delivered(), 1, 'a second report sends nothing')
  })

  test(`${target}: a popup that stays open hears of the one hand-over there is`, async () => {
    const flow = await start(target)
    assert.deepEqual(await flow.allow(), { ok: true, code: 'ok' })
    assert.equal(flow.delivered(), 1)
  })

  test(`${target}: the captcha page opens although the popup closed under the prompt`, async () => {
    const flow = await start(target, { closes: true })
    assert.equal(await flow.open(), undefined)
    assert.equal(flow.tabs(), 1)
  })

  test(`${target}: a popup that stays open gets one captcha tab`, async () => {
    const flow = await start(target)
    const result = await flow.open()
    assert.equal(result?.ok, true)
    assert.equal(flow.tabs(), 1)
  })

  test(`${target}: declining reads and opens nothing, also after a later grant`, async () => {
    const flow = await start(target, { answer: () => false })
    assert.deepEqual(await flow.allow(), { ok: false, code: 'denied' })
    flow.browser.fire('permissions.onAdded', granted)
    await settle()
    assert.deepEqual(await flow.open(), { ok: false, code: 'denied' })
    flow.browser.fire('permissions.onAdded', granted)
    await settle()
    assert.deepEqual([flow.delivered(), flow.reads(), flow.tabs()], [0, 0, 0])
  })

  test(`${target}: a captcha allowed after a declined session sends no session`, async () => {
    // Declined in a popup that closed: nobody told the background, and `cookies` is held for a site.
    const answers = [new Promise(() => {}), true]
    const flow = await start(target, { closes: true, grants: ['cookies', 'authenticationInfo'], answer: () => answers.shift() })
    await flow.allow()
    await flow.open()
    assert.equal(flow.tabs(), 1)
    assert.deepEqual([flow.delivered(), flow.reads()], [0, 0])
  })

  test(`${target}: a grant for another site or nobody's question does nothing`, async () => {
    const flow = await start(target, { grants: ['cookies', 'authenticationInfo', ORIGIN] })
    flow.browser.fire('permissions.onAdded', granted)
    await settle()
    await flow.browser.deliver({ type: 'rdownloader:handover-consent', id: SESSION.id, origin: ORIGIN }, { id: 'self' })
    flow.browser.fire('permissions.onAdded', { permissions: ['cookies'], origins: [`*://${HOST}/*`] })
    await settle()
    assert.deepEqual([flow.delivered(), flow.reads(), flow.tabs()], [0, 0, 0])
  })

  test(`${target}: with the popup gone, a request that stopped waiting is said`, async () => {
    for (const [click, notice] of [['allow', 'handoverRefusedNotWaiting'], ['open', 'captchaNotWaiting']]) {
      const flow = await start(target, { closes: true, waiting: [], captchas: [] })
      await flow[click]()
      assert.deepEqual([flow.delivered(), flow.reads(), flow.tabs()], [0, 0, 0])
      assert.deepEqual(flow.notices(), [`${notice}:${HOST}`])
      assert.ok(!flow.browser.held().includes(ORIGIN), 'the grant is given back at once')
    }
  })
}

test('a question left open for longer than its time counts no more', async () => {
  const browser = fakeBrowser('firefox', { local: PAIRED })
  const { ASKED_MS, createAfterGrant } = await loadIn(browser, 'after-grant.js')
  let now = 1_000
  const done = []
  const step = createAfterGrant({ api: browser.api, now: () => now })
  step.on('flow', async (id) => { done.push(id) })
  await step.ask('flow', 'a', ORIGIN)
  now += ASKED_MS + 1
  await step.onAdded(granted)
  assert.deepEqual(done, [])
  await step.ask('flow', 'b', ORIGIN)
  now += ASKED_MS
  await step.onAdded(granted)
  assert.deepEqual(done, ['b'])
})
