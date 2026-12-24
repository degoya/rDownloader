// What a browser with a stored sign-in password fills, and where (RD-1640-03). The scripts run in
// the page, in either browser; `seedChromium` puts the password where a person's "Save" would.
import assert from 'node:assert/strict'
import { createCipheriv, pbkdf2Sync } from 'node:crypto'
import { existsSync } from 'node:fs'
import { join } from 'node:path'
import { DatabaseSync } from 'node:sqlite'

import { within } from './service.mjs'

/** The pages with a field for a foreign secret. `always`: the field stands there on a fresh service. */
export const PAGES = [
  { path: '/settings/accounts?tab=accounts' },
  { path: '/settings/accounts?tab=logins', always: true },
  { path: '/settings/usenet?tab=servers', always: true },
  { path: '/settings/usenet?tab=indexers', always: true },
  { path: '/settings/network?tab=proxies', always: true },
  { path: '/settings/transfers?tab=remote' },
  { path: '/settings/transfers?tab=s3' },
  { path: '/settings/captcha' },
  { path: '/settings/notifications?tab=targets' },
  { path: '/settings/backup?tab=config' },
  { path: '/settings/backup?tab=full', always: true },
  { path: '/settings/backup?tab=restore' },
  { path: '/settings/security?tab=signin' }
]

/**
 * Adds two password fields that say what ours said before: nothing, and `off`. Each in a form of
 * its own, so neither is read as part of a form of the page. Added after the page's own fields
 * are there: once the first is filled, the browser has had its turn at all of them.
 */
export const ADD_CONTROLS = `
  for (const [id, off] of [['rd-e2e-unmarked', false], ['rd-e2e-off', true]]) {
    const form = document.createElement('form')
    const input = document.createElement('input')
    input.type = 'password'
    input.id = id
    if (off) input.setAttribute('autocomplete', 'off')
    form.append(input)
    document.body.append(form)
  }`

/** Whether a field is filled. Chromium shows a page the value only after a gesture; the style is there at once. */
const FILLED = '(field) => field.value !== "" || field.matches(":autofill")'

export const CONTROL_FILLED = `return (${FILLED})(document.getElementById('rd-e2e-unmarked'))`

/** Every field the browser could take for a credential, by the name a person reads, and whether it is filled. */
export const READ_FIELDS = `
  const filled = ${FILLED}
  const named = (field) => field.getAttribute('aria-label')
    || (field.labels && field.labels[0] && field.labels[0].textContent.trim())
    || field.dataset.testid || field.placeholder || field.id || '(unnamed)'
  return [...document.querySelectorAll('input[type="password"], input[type="text"], input:not([type]), textarea')]
    // The name a foreign secret is stored under is ours, and nobody sees it (RD-1650-01).
    .filter((field) => !field.hidden)
    .map((field) => ({
      name: named(field),
      kind: field.id.startsWith('rd-e2e-') ? 'control'
        : field.hasAttribute('data-1p-ignore') ? 'foreign'
        : field.type === 'password' ? 'sign-in' : 'text',
      autocomplete: field.getAttribute('autocomplete'),
      filled: filled(field)
    }))`

/**
 * The hidden names of the foreign secrets (RD-1650-01): how many there are, how many password fields
 * need one, and how many a person could come upon. One without a box is in neither the tab order nor
 * the accessibility tree; focus is asked for as well, because that is what the Tab key does.
 */
export const HIDDEN_NAMES = `
  const names = [...document.querySelectorAll('input[autocomplete="username"][data-1p-ignore]')]
  const reached = (name) => {
    name.focus()
    return document.activeElement === name || name.getClientRects().length > 0 || getComputedStyle(name).display !== 'none'
  }
  const before = document.activeElement
  const found = {
    names: names.length,
    needed: document.querySelectorAll('input[type="password"][data-1p-ignore]').length,
    reached: names.filter(reached).length
  }
  before?.focus?.()
  return found`

/**
 * Loads each page through `driver` (`open`, `run`, `waitReady`) and prints what was filled. Fails
 * when the control was not, because then the browser held no password and the run says nothing.
 */
export async function auditPages(driver, base, password) {
  const problems = []
  for (const { path, always } of PAGES) {
    await driver.open(`${base}${path}`)
    if (always) {
      await within(15_000, `a secret field on ${path}`, () => driver.run('return document.querySelector("[data-1p-ignore]") !== null'))
    } else {
      // Nothing to wait for by name: the page is there once its main part has had a field or a button for a moment.
      await within(15_000, `the page ${path}`, () => driver.run('return document.querySelectorAll("main button, main input").length > 0'))
      await new Promise((done) => setTimeout(done, 1_500))
    }
    problems.push(...await auditHere(driver, path, password))
  }
  assert.deepEqual(problems, [])
}

/** The fields on the page as it is now; what was filled and should not be. */
export async function auditHere(driver, where, password) {
  await driver.run(ADD_CONTROLS)
  await within(15_000, `the browser filling an unmarked field on ${where}`, () => driver.run(CONTROL_FILLED))
  const problems = []
  for (const field of await driver.run(READ_FIELDS)) {
    if (field.kind !== 'text' || field.filled) {
      console.log(`${driver.name} ${where} | ${field.kind} | ${field.name} | autocomplete=${field.autocomplete} | ${field.filled ? 'FILLED' : 'empty'}`)
    }
    if (field.kind === 'foreign' && field.filled) problems.push(`${where}: ${field.name} was filled`)
  }
  const hidden = await driver.run(HIDDEN_NAMES)
  console.log(`${driver.name} ${where} | hidden names ${hidden.names} of ${hidden.needed} | reached ${hidden.reached}`)
  if (hidden.names !== hidden.needed) problems.push(`${where}: ${hidden.needed} foreign secrets, ${hidden.names} hidden names`)
  if (hidden.reached > 0) problems.push(`${where}: a hidden name can be reached by keyboard or screen reader`)
  // Whatever its kind, a readable field never holds the password.
  const leaked = await driver.run(`return [...document.querySelectorAll('input:not([type="password"]), textarea')].some((field) => field.value === ${JSON.stringify(password)})`)
  if (leaked) problems.push(`${where}: the sign-in password stands in a readable field`)
  return problems
}

/**
 * Stores `password` for `origin`, without a user name, in a Chromium profile that has been started
 * once and is closed. The bubble that would store it is not reachable from a test. With
 * `--password-store=basic`, Playwright's default, Chromium on Linux encrypts the value with a
 * fixed key (`components/os_crypt`, prefix `v10`).
 */
export function seedChromium(profile, origin, password) {
  const key = pbkdf2Sync('peanuts', 'saltysalt', 1, 16, 'sha1')
  const cipher = createCipheriv('aes-128-cbc', key, Buffer.alloc(16, 0x20))
  const encrypted = Buffer.concat([Buffer.from('v10'), cipher.update(password, 'utf8'), cipher.final()])
  // Microseconds since 1601, Chromium's clock.
  const now = (BigInt(Date.now()) + 11_644_473_600_000n) * 1000n
  const known = {
    origin_url: `${origin}/`,
    action_url: '',
    username_element: '',
    username_value: '',
    password_element: '',
    password_value: encrypted,
    submit_element: '',
    signon_realm: `${origin}/`,
    date_created: now,
    date_last_used: now,
    date_password_modified: now,
    blacklisted_by_user: 0,
    scheme: 0,
    times_used: 1
  }
  const database = new DatabaseSync(loginData(profile))
  try {
    const columns = database.prepare('PRAGMA table_info(logins)').all()
    const values = {}
    for (const column of columns) {
      if (column.name in known) values[column.name] = known[column.name]
      // A column this version added and will not do without.
      else if (column.notnull && column.dflt_value === null && !column.pk) values[column.name] = /INT/i.test(column.type) ? 0 : /BLOB/i.test(column.type) ? Buffer.alloc(0) : ''
    }
    const names = Object.keys(values)
    database.prepare(`INSERT INTO logins (${names.join(', ')}) VALUES (${names.map(() => '?').join(', ')})`).run(...Object.values(values))
  } finally {
    database.close()
  }
}

const loginData = (profile) => join(profile, 'Default', 'Login Data')

/** Whether a running Chromium has made its store. It keeps the file locked until it is closed. */
export const hasLoginStore = (profile) => existsSync(loginData(profile))

/** Whether the store of a closed Chromium has its table of logins. */
export function hasLoginTable(profile) {
  if (!existsSync(loginData(profile))) return false
  const database = new DatabaseSync(loginData(profile), { readOnly: true })
  try {
    return database.prepare('SELECT 1 FROM sqlite_master WHERE name = \'logins\'').get() !== undefined
  } finally {
    database.close()
  }
}
