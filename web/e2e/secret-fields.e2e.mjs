// A browser that has stored the sign-in password fills it at the sign-in and into no field for
// another secret (RD-1640-03): real Firefox through geckodriver, real Chromium through Playwright,
// each with the password in its own store, against a fresh service.
//
//   RD_E2E_SERVER=…/rdownloader node --test web/e2e/secret-fields.e2e.mjs
//
// Firefox and geckodriver as in firefox.e2e.mjs; Chromium from `playwright install chromium`, in
// its new headless mode, because the headless shell has no password manager. RD_E2E_SECRET_BROWSERS
// (`firefox`, `chromium`; default both) narrows the run. Linux only: see `seedChromium`.
//
// On every page two more password fields are added, one that says nothing and one with `off`: the
// first has to be filled, or the run proves nothing. Every field is printed with its result. What
// a password manager's extension does is not covered; that is a check by hand. Neither is Chromium's
// question whether to store a password: it is no part of a page and Playwright does not reach it
// (measured by hand on a virtual screen, RD-1650-01).
import assert from 'node:assert/strict'
import { mkdtempSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { after, before, describe, test } from 'node:test'

import { chromium } from 'playwright'

import { auditHere, auditPages, hasLoginStore, hasLoginTable, seedChromium } from './lib/secret-fields.mjs'
import { BUDGET_MS, Session, freePort, marker, startService, stop, within } from './lib/service.mjs'
import { Firefox } from './lib/webdriver.mjs'

const SERVER = process.env.RD_E2E_SERVER
const WORK = process.env.RD_E2E_WORK || mkdtempSync(join(tmpdir(), 'rd-e2e-secret-fields-'))
const BROWSERS = (process.env.RD_E2E_SECRET_BROWSERS || 'firefox,chromium').split(',')
const PASSWORD = `e2e-${marker('pw')}`
const SIGN_IN = 'form input[type="password"][autocomplete="current-password"]'
const ARCHIVE = '[data-testid="collector-intake-password"]'

let service

before(async () => {
  assert.ok(SERVER, 'RD_E2E_SERVER names the rdownloader binary')
  service = await startService({ binary: SERVER, port: await freePort(), workDir: join(WORK, 'service') })
  const session = new Session(service.base)
  await session.signIn(PASSWORD)
  await session.expect(200, 'POST', '/api/v1/setup/complete')
})

after(async () => {
  await stop(service?.child)
  console.log(`logs in ${WORK}`)
})

/** The three claims every browser is asked for, through one small driver. */
function claims(driver) {
  test('fills the sign-in, and the filled password signs in', { timeout: 90_000 }, async () => {
    await driver().open(service.base)
    await within(BUDGET_MS.linkArrival, 'the sign-in filled', () => driver().run(`
      const field = document.querySelector('${SIGN_IN}')
      return field !== null && (field.value !== '' || field.matches(':autofill'))`))
    await driver().click('form button[type="submit"]')
    await within(BUDGET_MS.linkArrival, 'the signed-in interface', () => driver().run(`return document.querySelector('${SIGN_IN}') === null`))
  })

  test('leaves the archive password of new links empty', { timeout: 90_000 }, async () => {
    await driver().open(`${service.base}/linkgrabber`)
    await driver().openIntake()
    await within(BUDGET_MS.linkArrival, 'the dialog for new links', () => driver().run(`return document.querySelector('${ARCHIVE}') !== null`))
    assert.deepEqual(await auditHere(driver(), 'the dialog for new links', PASSWORD), [])
    assert.deepEqual(
      await driver().run(`const field = document.querySelector('${ARCHIVE}'); return [field.type, field.value]`),
      ['text', '']
    )
  })

  test('fills no foreign secret on any settings page', { timeout: 300_000 }, () => auditPages(driver(), service.base, PASSWORD))
}

/** Presses the button that opens the dialog, by its text: it has no other mark. */
const OPEN_INTAKE = `
  const button = [...document.querySelectorAll('button')].find((entry) => entry.textContent.trim() === 'Add links' || entry.getAttribute('aria-label') === 'Add links')
  button?.click()
  return button !== undefined`

describe('Firefox with the sign-in password stored', { skip: !BROWSERS.includes('firefox') }, () => {
  let firefox
  const driver = {
    name: 'Firefox',
    open: (url) => firefox.open(url),
    run: (script) => firefox.run(script),
    click: (selector) => firefox.click(selector),
    openIntake: () => within(BUDGET_MS.linkArrival, 'the button for new links', () => firefox.run(OPEN_INTAKE))
  }

  before(async () => {
    firefox = await Firefox.start({
      workDir: join(WORK, 'firefox'),
      // The driver turns both off for its sessions; a person's Firefox has them on.
      prefs: { 'signon.rememberSignons': true, 'signon.autofillForms': true, 'intl.accept_languages': 'en-US' }
    })
    const stored = await firefox.inBrowser(`
      const [origin, password] = arguments
      const login = Cc['@mozilla.org/login-manager/loginInfo;1'].createInstance(Ci.nsILoginInfo)
      // An empty form address matches every form of the origin, as an imported login does.
      login.init(origin, '', null, '', password, '', '')
      return Services.logins.addLoginAsync(login).then(() => Services.prefs.getBoolPref('signon.autofillForms'))
    `, service.base, PASSWORD)
    assert.equal(stored, true, 'Firefox stores the password and fills forms')
  })
  after(() => firefox?.quit())

  claims(() => driver)

  /** Every stored login of the service, as user name and password. */
  const logins = () => firefox.inBrowser(`
    return Services.logins.getAllLogins().then((all) => all.map((login) => ({ username: login.username, password: login.password })))`)

  /** Submits the form for the backup passphrase and gives the answer that stores what Firefox offers. */
  async function storePassphrase(...values) {
    await firefox.open(`${service.base}/settings/backup?tab=full`)
    const form = '[data-testid="full-backup-key"]'
    await within(BUDGET_MS.linkArrival, 'the passphrase form', () => firefox.run(`
      const fields = document.querySelectorAll('${form} input[type="password"]')
      fields.forEach((field, index) => { field.id = 'rd-e2e-passphrase-' + index })
      return fields.length === ${values.length}`))
    for (const [index, value] of values.entries()) await firefox.fill(`#rd-e2e-passphrase-${index}`, value)
    await firefox.click(`${form} button[type="submit"]`)
    await within(BUDGET_MS.linkArrival, 'the question of Firefox', () => firefox.inBrowser(
      'return PopupNotifications.getNotification("password", gBrowser.selectedBrowser) !== null'))
    // Its button takes no press in the first moment, against a click meant for the page.
    await new Promise((done) => setTimeout(done, 1_500))
    console.log(`Firefox asks: ${await firefox.inBrowser(`
      const button = document.getElementById('password-notification').button
      const asked = button.label + ' for "' + document.getElementById('password-notification-username').value + '"'
      button.click()
      return asked`)}`)
    await within(BUDGET_MS.linkArrival, 'the stored passphrase', async () => (await logins()).some((login) => login.password === values.at(-1)))
  }

  // Firefox asks after every password field, `new-password` too, and a person may well say yes. A
  // changed passphrase is a case of its own: a form with an old and a new password and no user name
  // is taken for a change of the one stored login (RD-1650-01).
  test('stores a foreign secret beside the sign-in password and never in its place', { timeout: 120_000 }, async () => {
    const first = `e2e-${marker('foreign')}-passphrase`
    const second = `e2e-${marker('foreign')}-passphrase`
    const signIn = { username: '', password: PASSWORD }
    await storePassphrase(first, first)
    const [name] = (await logins()).filter((login) => login.password === first).map((login) => login.username)
    assert.ok(name, 'the passphrase is stored under a name of its own')
    assert.deepEqual((await logins()).filter((login) => login.username === ''), [signIn])
    await storePassphrase(first, second, second)
    assert.deepEqual((await logins()).filter((login) => login.username === ''), [signIn])
    assert.deepEqual((await logins()).filter((login) => login.username !== ''), [{ username: name, password: second }])
  })

  test('still fills the sign-in password at the sign-in', { timeout: 90_000 }, async () => {
    await firefox.call('DELETE', '/cookie')
    await firefox.open(service.base)
    await within(BUDGET_MS.linkArrival, 'the sign-in filled', () => firefox.run(`
      return document.querySelector('${SIGN_IN}')?.value === ${JSON.stringify(PASSWORD)}`))
  })
})

describe('Chromium with the sign-in password stored', { skip: !BROWSERS.includes('chromium') }, () => {
  const profile = join(WORK, 'chromium')
  let context
  let page
  const launch = () => chromium.launchPersistentContext(profile, {
    channel: 'chromium',
    headless: process.env.RD_E2E_HEADED !== '1',
    locale: 'en-US',
    // An automated browser keeps its password manager out of the way.
    ignoreDefaultArgs: ['--enable-automation']
  })
  const driver = {
    name: 'Chromium',
    open: (url) => page.goto(url),
    run: (script) => page.evaluate(`(() => { ${script} })()`),
    click: (selector) => page.locator(selector).first().click(),
    openIntake: () => within(BUDGET_MS.linkArrival, 'the button for new links', () => driver.run(OPEN_INTAKE))
  }

  before(async () => {
    context = await launch()
    await within(BUDGET_MS.linkArrival, 'the store of the Chromium profile', () => hasLoginStore(profile))
    await context.close()
    await within(BUDGET_MS.linkArrival, 'the logins of the Chromium profile', () => hasLoginTable(profile))
    seedChromium(profile, service.base, PASSWORD)
    context = await launch()
    console.log(`Chromium ${context.browser()?.version() ?? '(version unknown)'}`)
    page = context.pages()[0] ?? await context.newPage()
  })
  after(() => context?.close())

  claims(() => driver)
})
