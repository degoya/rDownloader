import { hostPattern, isLoopback, normalizeServer, ping, sendsTokenInClear } from './api.js'
import { api, loadConfig, localizePage, message, saveConfig } from './browser.js'
import { MAX_TYPES, browserOnlyEntries, normalizeMode, parseExtensions } from './file-types.js'
import { loadSites, revokeSite } from './files.js'
import { grantPattern, manifestOf } from './grants.js'

/** The origin to request for a server, or null when it is not an address. */
function requestPattern(server, manifest) {
  return hostPattern(server) ? grantPattern(new URL(normalizeServer(server)), manifest) : null
}

/**
 * Makes sure the host permission this server needs is held.
 *
 * Returns `'granted'`, `'denied'`, `'deniedLoopback'` or `'invalid'`.
 *
 * Nothing is awaited before the request: Firefox takes `permissions.request` only while it
 * handles the click and throws after any awaited call (bug 1398833). Nothing needs to be checked
 * first either — for what is already granted it answers true without a prompt. There is no
 * loopback shortcut: only the addresses the manifest declares are held from the start
 * (RD-109-24).
 */
export async function ensurePermission(server, permissions = api.permissions, manifest = manifestOf(api)) {
  const pattern = requestPattern(server, manifest)
  if (!pattern) return 'invalid'
  const origins = [pattern]
  try {
    if (await permissions.request({ origins })) return 'granted'
  } catch (error) {
    // The browser refused the call itself; a grant given elsewhere still counts.
    console.warn('rDownloader: the permission request failed', error)
    if (await Promise.resolve().then(() => permissions.contains({ origins })).catch(() => false)) return 'granted'
  }
  return isLoopback(server) ? 'deniedLoopback' : 'denied'
}

/** The message key and tone for the outcome of a connection test. */
export function connectionStatus(server, result) {
  if (!hostPattern(server)) return { key: 'serverInvalid', substitutions: undefined, ok: false }
  if (result.ok) return { key: 'connected', substitutions: [result.version ?? '?'], ok: true }
  if (result.status === 401) return { key: 'errorUnauthorized', substitutions: undefined, ok: false }
  return { key: 'sendFailed', substitutions: [result.message ?? ''], ok: false }
}

/** The message key and tone for the outcome of a save. */
export function saveStatus(outcome) {
  if (outcome === 'granted') return { key: 'saved', ok: true }
  if (outcome === 'invalid') return { key: 'serverInvalid', ok: false }
  if (outcome === 'deniedLoopback') return { key: 'permissionDeniedLoopback', ok: false }
  return { key: 'permissionDenied', ok: false }
}

/**
 * What the options page says under the list of file types (RD-1440-08), as message keys with
 * their substitutions: entries that are no file extension, entries beyond the cap, an empty
 * `only` list, and the selected types the browser downloads itself — those reach rDownloader only
 * from a site the person allowed, otherwise they stay in the browser.
 */
export function typesNotices(mode, text) {
  const { extensions, invalid, overflow } = parseExtensions(text)
  const notices = []
  if (invalid.length) notices.push({ key: 'optionsInterceptTypesInvalid', substitutions: [invalid.join(', ')] })
  if (overflow) notices.push({ key: 'optionsInterceptTypesTooMany', substitutions: [String(MAX_TYPES)] })
  if (normalizeMode(mode) === 'only') {
    if (!extensions.length) notices.push({ key: 'optionsInterceptTypesEmpty', substitutions: undefined })
    const own = browserOnlyEntries(extensions)
    if (own.length) notices.push({ key: 'optionsInterceptTypesBrowserOnly', substitutions: [own.join(', ')] })
  }
  return notices
}

/** Greys the list out while every download is taken, and says what the list means. */
function showTypes() {
  const mode = document.getElementById('intercept-mode').value
  const types = document.getElementById('intercept-types')
  types.disabled = normalizeMode(mode) === 'all'
  const notices = types.disabled ? [] : typesNotices(mode, types.value)
  const notice = document.getElementById('intercept-types-notice')
  notice.textContent = notices.map(({ key, substitutions }) => message(key, substitutions)).join(' ')
  notice.hidden = notices.length === 0
}

/** Shows the warning under the address while it points at another machine over plain http. */
function showTransportWarning() {
  const server = document.getElementById('server').value.trim()
  document.getElementById('server-insecure').hidden = !server || !sendsTokenInClear(server)
}

function setStatus(text, ok) {
  const status = document.getElementById('status')
  status.textContent = text
  status.className = ok ? 'ok' : 'error'
}

/**
 * The sites allowed to hand NZB, torrent and ZIP files over (RD-130-16), each with the button
 * that takes the consent back. A consent is given in the popup, on the site itself.
 */
async function renderFileSites() {
  const list = document.getElementById('file-sites')
  const sites = await loadSites(api)
  list.replaceChildren()
  for (const host of sites) {
    const item = document.createElement('li')
    const name = document.createElement('span')
    name.textContent = host
    const button = document.createElement('button')
    button.className = 'secondary'
    button.textContent = message('optionsFilesRevoke')
    button.addEventListener('click', async () => {
      await revokeSite(api, host)
      setStatus(message('filesRevoked', [host]), true)
      await renderFileSites()
    })
    item.append(name, button)
    list.append(item)
  }
  document.getElementById('file-sites-none').hidden = sites.length > 0
}

async function init() {
  localizePage(message('extName'))
  void renderFileSites()
  const config = await loadConfig()
  document.getElementById('server').value = config.server
  document.getElementById('server').addEventListener('input', showTransportWarning)
  showTransportWarning()
  document.getElementById('token').value = config.token
  document.getElementById('intercept').checked = config.interceptDownloads !== false
  document.getElementById('intercept-enqueue').checked = config.interceptEnqueue === true
  document.getElementById('click-and-load').checked = config.clickAndLoad !== false
  document.getElementById('intercept-mode').value = config.interceptMode
  document.getElementById('intercept-types').value = config.interceptTypes.join(' ')
  document.getElementById('intercept-mode').addEventListener('change', showTypes)
  document.getElementById('intercept-types').addEventListener('input', showTypes)
  showTypes()
  document.getElementById('save').addEventListener('click', async () => {
    const server = normalizeServer(document.getElementById('server').value)
    const token = document.getElementById('token').value.trim()
    const interceptDownloads = document.getElementById('intercept').checked
    const interceptEnqueue = document.getElementById('intercept-enqueue').checked
    const clickAndLoad = document.getElementById('click-and-load').checked
    const interceptMode = normalizeMode(document.getElementById('intercept-mode').value)
    const interceptTypes = parseExtensions(document.getElementById('intercept-types').value).extensions
    const outcome = await ensurePermission(server)
    const status = saveStatus(outcome)
    if (outcome !== 'granted') {
      setStatus(message(status.key), status.ok)
      return
    }
    await saveConfig({ server, token, interceptDownloads, interceptEnqueue, interceptMode, interceptTypes, clickAndLoad })
    document.getElementById('server').value = server
    // The list as it is stored: normalised, without what was dropped.
    document.getElementById('intercept-types').value = interceptTypes.join(' ')
    showTypes()
    setStatus(message(status.key), status.ok)
  })
  document.getElementById('test').addEventListener('click', async () => {
    const server = normalizeServer(document.getElementById('server').value)
    const token = document.getElementById('token').value.trim()
    if (!hostPattern(server)) {
      setStatus(message('serverInvalid'), false)
      return
    }
    setStatus(message('testing'), true)
    const status = connectionStatus(server, await ping({ server, token }))
    setStatus(message(status.key, status.substitutions), status.ok)
  })
}

// The options page is the only consumer; a test imports the exports above and never runs this.
if (globalThis.document) void init()
