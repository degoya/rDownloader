// The step after a permission prompt, done by the background (RD-1740-03).
//
// The popup asks for a grant, and what the person clicked for follows it: a session is handed over,
// a captcha's page opens. Firefox closes the popup at the click on the prompt, so the popup cannot
// be the one to go on. It says first what it asks for; the background goes on once the browser
// reports the grant, and a popup that is still there gets the outcome of that same run.
//
// One question counts, the last one. A popup that closed at "Deny" cannot take its question back,
// and a later grant for the same site must not answer it: so a new question replaces the old one,
// and an unanswered one ends by itself.

/** The `storage.session` key: the background may sleep while the prompt is open. */
const ASKED_KEY = 'grantAsked'

/** How long an unanswered question counts. */
export const ASKED_MS = 5 * 60_000

export function createAfterGrant({ api, now = Date.now }) {
  const flows = new Map()
  // Runs by flow and id: the popup's own message and the browser's report ask for the same one.
  const runs = new Map()
  let memory = null
  let queue = Promise.resolve()

  /** One access at a time; the question and its grant arrive as two events. */
  function inTurn(work) {
    const done = queue.then(work)
    queue = done.then(() => undefined, () => undefined)
    return done
  }

  // A store that refuses leaves the question unknown: then the popup goes on itself, or nobody does.
  async function load() {
    const store = api.storage?.session
    if (!store) return memory
    try {
      return (await store.get({ [ASKED_KEY]: null }))?.[ASKED_KEY] ?? null
    } catch {
      return null
    }
  }

  async function save(asked) {
    const store = api.storage?.session
    if (!store) {
      memory = asked
      return
    }
    try {
      await store.set({ [ASKED_KEY]: asked })
    } catch {
      // see above
    }
  }

  /** Names what a grant is followed by: `step(id, origin)` for the questions of `flow`. */
  function on(flow, step) {
    flows.set(flow, step)
  }

  /** The popup is about to show the prompt for `origin`. */
  function ask(flow, id, origin) {
    runs.delete(`${flow} ${id}`)
    return inTurn(() => save({ flow, id, origin, at: now() }))
  }

  /** The person said no, in a popup that could still say so. */
  function withdraw(flow, id) {
    return inTurn(async () => {
      const asked = await load()
      if (asked?.flow === flow && asked.id === id) await save(null)
    })
  }

  /** The popup goes on itself: its question is settled, and a run already going is its own. */
  function run(flow, id, step) {
    const key = `${flow} ${id}`
    const going = runs.get(key)
    if (going) return going
    const started = withdraw(flow, id).then(step)
    runs.set(key, started)
    const ended = () => { if (runs.get(key) === started) runs.delete(key) }
    started.then(ended, ended)
    return started
  }

  /** The browser granted something: goes on when it is what was asked for last. */
  async function onAdded(added) {
    const asked = await inTurn(async () => {
      const last = await load()
      if (!last || now() - last.at > ASKED_MS || !added?.origins?.includes(last.origin)) return null
      await save(null)
      return last
    })
    const step = asked && flows.get(asked.flow)
    const key = asked && `${asked.flow} ${asked.id}`
    if (!step || runs.has(key)) return
    // Kept after its end, for the popup that hears of the grant later; the next question drops it.
    const started = Promise.resolve(step(asked.id, asked.origin))
    runs.set(key, started)
    await started
  }

  return { on, ask, withdraw, run, onAdded }
}
