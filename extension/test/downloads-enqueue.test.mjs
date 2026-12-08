// RD-1540-04: an intercepted download and the queue -- the option, and the pairing that may not
// queue. Apart from downloads.test.mjs, which keeps the hand-over itself.
import assert from 'node:assert/strict'
import { test } from 'node:test'

import { setupInterceptor as setup } from './fakes.mjs'

const ITEM = { id: 7, url: 'https://files.test/report.pdf', filename: 'report.pdf' }

// A taken-over download goes straight to the queue only with the option switched on.
test('an intercepted download asks for the queue only with the option on', async () => {
  const calls = []
  const off = setup({ calls })
  await off.interceptor.onDownloadCreated(ITEM)
  assert.equal(off.bodies[0].enqueue, undefined, 'off by default: the LinkGrabber, as before')
  assert.ok(calls.some(([name, body]) => name === 'notify' && body === 'interceptSent'))

  const queued = []
  const on = setup({ calls: queued, config: { interceptEnqueue: true } })
  await on.interceptor.onDownloadCreated(ITEM)
  assert.equal(on.bodies.length, 1)
  assert.equal(on.bodies[0].enqueue, true)
  assert.equal(on.bodies[0].source, 'browser_download')
  assert.ok(queued.some(([name, body]) => name === 'notify' && body === 'interceptQueued'))
  assert.ok(queued.some(([name]) => name === 'cancel'), 'the browser copy is let go as before')
})

// A pairing without "May download directly" is refused before anything is stored; the download
// then goes to the LinkGrabber rather than being lost, and the notice says why.
test('an intercepted download a pairing may not queue goes to the LinkGrabber', async () => {
  const calls = []
  const bodies = []
  const { interceptor } = setup({
    calls,
    config: { interceptEnqueue: true },
    submit: async (_config, body) => {
      bodies.push(body)
      calls.push(['submit'])
      return body.enqueue
        ? { ok: false, status: 403, code: 'auth.scope_insufficient', message: 'no', links: 0 }
        : { ok: true, status: 201, code: null, message: null, links: 1 }
    }
  })
  await interceptor.onDownloadCreated(ITEM)
  assert.deepStrictEqual(bodies.map((body) => body.enqueue), [true, undefined])
  assert.ok(calls.some(([name, body]) => name === 'notify' && body === 'interceptQueueRefused'))
  assert.ok(calls.some(([name]) => name === 'cancel'))
  assert.ok(!calls.some(([name]) => name === 'resume'))
})
