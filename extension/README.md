# rDownloader browser extension

Companion for NAS/Docker setups where the desktop capture agent cannot be installed: a
context-menu entry **Send link to rDownloader** on links and pages, a popup that sends the
current page or the links in your clipboard, interception of regular browser downloads, and a
second context-menu entry that shares a site's session with rDownloader for one domain. That one
is in the page's context menu only — there is no button for it in the toolbar or the popup. It
also answers Click'n'Load 2 when no desktop agent runs (below). The capture agent remains the
option for clipboard monitoring and `.nzb` file association, and keeps Click'n'Load whenever it
runs.

Every hand-over is announced once, by the extension: a notification for the context menu, an
intercepted download, a file and Click'n'Load, the popup's own status line — with the number of
links, or why rDownloader refused them — for what the popup sends. The service marks these intakes,
so neither the web interface nor the desktop agent announces them a second time (RD-1270-05).

## Straight to the downloads

Beside each of the three LinkGrabber entries (link, page, selection) the context menu has a
**Download with rDownloader** entry (RD-1540-04). It sends the same links with `enqueue`: they
still go the whole LinkGrabber way — resolution, media detection, link filters, duplicate and
category rules, packages — and once checked the online ones are queued; whatever needs a look
(offline, a duplicate, a media link without a format, …) waits in the LinkGrabber. The option
**Download taken-over downloads straight away** does the same for intercepted downloads; it is
off by default (`interceptEnqueue` in `storage.local`), since nothing asks when the browser starts
one. Both need a pairing with **May download directly** (`capture:queue`, ticked when the token is
created in the web interface); without it the service refuses before storing anything, and the
extension hands the same links to the LinkGrabber instead and says why.

## Download interception

A regular browser download is paused, handed to the LinkGrabber together with the metadata
needed to repeat the request, and only removed from the browser once the server has accepted it.
A failed handoff resumes it in the browser, so an unreachable server never loses a download.
Everything that can keep a download in the browser — an unreachable server, a request the
extension should have seen and did not — is decided *before* the pause: Firefox's pause is a
cancel, and its resume a ranged request that a signed or generated address refuses
(`NS_ERROR_ENTITY_CHANGED`). Where a resume after a failed handoff still fails, the extension
starts the download again from its address.
Interception can be switched off globally in the options or with the same switch at the top of
the toolbar popup, and each individual download can be kept in the browser from its notification.

### Which file types

The options decide which downloads are taken over by their file type (RD-1440-08):

- **All downloads** — the default, and the behaviour before the list existed.
- **Only these file types** — only a download of a listed type goes to rDownloader; an empty list
  takes none.
- **All except these file types** — every download but the listed types.

The list holds file extensions separated by spaces, commas or new lines. `.dlc`, `dlc`, `*.dlc`
and `.DLC` are the same entry; entries are lowercased, duplicates and empties dropped, and an
entry that is no file extension (`a/b`, `x..y`) or longer than 24 characters is ignored, which
the options page names. At most 64 entries are kept. Both are stored in `storage.local` as
`interceptMode` (`all`, `only`, `except`) and `interceptTypes` (the normalised list).

A download's type is read from the same places as below: its file name, its address and the
address it ended at, an observed `Content-Disposition`, and the content type the browser reports
(`application/x-nzb`, `application/x-bittorrent`, the ZIP types and the container types). The
list decides **first**: a download it leaves out stays with the browser without a word, and
Firefox's byte copy (below) is not even attached to it. A download it lets through goes the way
it went before. That includes the browser-only types of the next section — **only `.dlc`**
means a `.dlc` still reaches rDownloader only from a site you allowed, and otherwise stays in the
browser; the options page says so next to such an entry.

### What stays in the browser

The handoff carries the address, not the file: rDownloader fetches it again, without the
browser's cookies. Some downloads only the browser can fetch, so the extension leaves them alone
(RD-120-63):

- **NZB, torrent and ZIP files and link containers** are never intercepted, and nothing is said
  about it. They are recognised by the type the browser reports (`application/x-nzb`,
  `application/x-bittorrent`, `application/zip`, `application/x-zip-compressed`, and for
  containers `application/dlc`, `application/x-dlc`, `application/x-ccf`, `application/x-rsdf`) or
  by a `.nzb`, `.torrent`, `.zip`, `.dlc`, `.ccf`, `.rsdf`, `.rdlinks` or `.crawljob` ending on the
  file name, the address or an observed `Content-Disposition` (containers since RD-1260-11:
  rDownloader fetching one again would download the container, not import it). This is the case the rule
  exists for: a Newznab indexer's cart (NNTmux's `/getnzb/…`) answers only the signed-in
  session, and a fetch without it gets an error page; a one-time link is spent before the
  extension even hears of the download.
- A download whose request the extension **observed as a `POST`** (below).

To get those files into rDownloader anyway, point a **hotfolder** at the browser's download
folder (routing page, **Hotfolders** tab; one poll interval for all watched folders, 30 seconds
by default). It picks up `.nzb` and `.torrent` files once the browser has finished them —
`.part` and `.crdownload` files are not candidates — and routes them like any other intake. A
watched folder does not take `.zip`: unpack an indexer's ZIP into that folder, or upload the NZBs
in the LinkGrabber — or allow the site, below.

### Files from a site you allowed

For a site you allow, its NZB, torrent, ZIP and link-container downloads go to rDownloader after
all (RD-130-16). Open the popup **on that site** and press **Hand NZB, torrent, ZIP and container
files (DLC) from … to rDownloader**; the browser asks for access to that one host, both schemes
(`*://<host>/*`), and for `cookies`. The manifest's optional host permission is the one pattern
`*://*/*`: Chrome grants an optional request only when a single manifest pattern covers it, and
refused `*://<host>/*` without a prompt beside `http://*/*` and `https://*/*` (RD-1460-02). The same
button takes the consent back, and the options page lists every allowed site with a **Revoke**
button. Without a consent nothing changes: the file stays in the browser, as above. **Take over
browser downloads** has to be on.

rDownloader then takes the file in one of two ways, and never fetches it a second time:

- **Firefox hands over the bytes it received.** `webRequest.filterResponseData` copies the
  response of the navigation and holds it back from the browser until rDownloader has it. Taken,
  the browser gets nothing and its empty download is removed; refused, the browser receives every
  byte and finishes the download as before. Only the Firefox build carries `webRequestBlocking`
  and `webRequestFilterResponse`. **Firefox may drop such a filter for a response it turns into
  a download** (Mozilla bug 1787119: the stream is retargeted to the download handler before
  the filter sees data); the extension then falls back to the second way.
- **The address and that host's cookies** (Chrome, and Firefox's fallback). The extension reads
  exactly the cookies the browser would send to the download's address (`cookies.getAll({ url
  })`), and posts address, cookies — as the Netscape rows a session share sends — referrer and
  user agent to `POST /api/v1/capture/file`. A cookie the browser would not send to that
  address refuses the hand-over.
  rDownloader fetches it **once**, sends the cookies only to that address's own scheme, host and
  port — a redirect elsewhere goes without them — and keeps them nowhere: no cookie store, no
  row, no log line. The browser has usually fetched the file already, so an indexer counts this
  as a second download (not three or four, as a LinkGrabber hand-over would).

- **A file the page builds itself** (both browsers, RD-1460-02). Some sites never serve a
  container from an address: the page assembles it in script and downloads it from a `blob:`
  address it revokes right after the click, which no download hand-over can read. On an allowed
  site the extension registers two content scripts (`scripting.registerContentScripts`, for
  exactly the allowed hosts, renewed whenever the list or a grant changes):
  `src/page-files-main.js` in the page's own world remembers each blob the page turns into an
  address and holds back the download of an NZB, torrent, ZIP or link container (by name or blob
  type, at most 16 MiB) and posts its bytes as base64 text — Firefox shows a content script no
  `ArrayBuffer` of the page (RD-1470-03); `src/page-files-relay.js` carries that text to the background, which
  applies the same rules as above — token, **Take over browser downloads**, the type list, the
  site's consent read from the browser's own address of the frame — and posts them to
  `POST /api/v1/capture/file`. A page could post such a file without the person, so the relay
  forwards one only while the browser says the person has just used the page
  (`navigator.userActivation.isActive`, about five seconds after a click), and the background takes
  at most 20 files per tab and minute (RD-1480-03); anything beyond stays in the browser. Taken, the page's download never starts; refused, not ours or
  unanswered within 30 seconds, the browser gets the file from a fresh address after all.
  Why a file stayed in the browser is written to the extension's console
  (`rDownloader: a page's file stays in the browser (…)`).

rDownloader takes an NZB, a `.torrent`, or a ZIP of NZBs (NNTmux's `/getnzb?id=…&zip=1`, one
import per NZB inside; a ZIP with one broken NZB is refused whole). An NZB lands as an import in
the LinkGrabber, a torrent as a LinkGrabber package. A link container goes through the container
import into the LinkGrabber (RD-1260-11); the service knows it by its name, so a container only
its content type announced is handed over with the matching ending added. A DLC or CCF needs DLC
import switched on in the settings; otherwise the browser keeps it and the notice says why. Anything else — a ZIP of photos, an expired
session's login page — is refused and stays in the browser without a notice; any other failure
says why and leaves the browser its copy. The browser's copy is removed only after rDownloader
took the file. A hotfolder on the browser's download folder can see that copy for a moment; an
NZB that arrives twice is one import, because imports are keyed by the file's hash.

The session share and the session handover below give `cookies` back after their read; while a
site holds this consent, they leave it granted, and they never take that site's own grant.

A download the page started with a **`POST`** is not handed over. Repeating such a request needs
its body, and the extension does not read request bodies: the path that once did was never
reachable in a normal installation — nothing in the extension ever asked for the broad host
access it required — so it was removed rather than made reachable (RD-109-20). Such a download
stays with the browser, which finishes it, and the notification says why. rDownloader's own
capture contract still accepts a body; the extension simply never sends one.

"We watched and saw nothing" and "we could not watch" are two different answers, and the
extension keeps them apart. `webRequest` events only arrive for addresses the extension holds
host access for, so in a normal installation it observes nothing at all — a plain download is
then handed over on what the download API itself reports, as it always was. That has a price
worth saying plainly: neither Chrome's nor Firefox's download API names the method, so **a
normal installation cannot tell a `POST` from a `GET` and still hands such a download over** as a
`GET`. Only a `POST` the extension actually saw is kept, and since the observed-`POST` check runs
before the pause, the browser's download is never paused for it. Where the extension
*does* hold host access for the address and still finds no matching request, the download is
kept by the browser and says so, because a request that was started by a form and then aged out
of the correlation buffer is exactly the one that must not be repeated as a `GET`. "Could
watch" also needs a background that was running: Firefox suspends an idle background page and
wakes it for the download, not for the request in front of it, so a download that began less
than the correlation window after the background started counts as unobserved and is handed
over as a `GET`.

The buffer holds fifty requests, and a `GET` is dropped from it before any `POST`: a page that
polls in the background used to push the one entry that decides a handoff out of the window
within seconds.

A service that does not answer at all is reported as unreachable, and the browser keeps the
download.

Chrome puts the extension's service worker to sleep after about thirty idle seconds. What has to
be said once — the "configure server and token first" hint — and the capture version negotiated
with the service therefore live in `storage.session` with an expiry, not in the worker's memory:
as memory they came back on every single download, which turned one hint into a nuisance and put
an extra `/capture/ping` in front of every handoff. They are gone when the browser restarts, which is the right lifetime for them.

Credential-bearing headers such as `Cookie` and `Authorization` are dropped in the extension and
again on the server; they never travel with a captured link.

## Click'n'Load without the desktop agent

A hoster page with a Click'n'Load button asks `http://127.0.0.1:9666/` whether a downloader
listens, and shows its button only if one answers. Without the desktop agent — rDownloader on a
NAS, a computer the agent is not installed on — nothing does. The extension cannot open a port,
so it takes those requests in the browser instead (RD-1260-10):

- **From the sites you allowed only**, the same list as under *Files from a site you allowed*
  above: the host grant given there is what lets the browser show the extension a page's request
  to the port at all. A page from any other site is left alone.
- **On the agent's port only.** Chrome's manifest and its listener name port 9666. Firefox reads no
  port in a match pattern — one with a port matches nothing there (Mozilla bugs 1362809, 1468162),
  so until RD-1480-01 no Click'n'Load request ever reached the Firefox build. Its manifest names
  the two hosts, its listener the agent's paths (`/jdcheck.js`, `/flash…`), and `cnlRoute` checks
  the port of every request in either browser.
- **The agent first.** Before it answers a page, the extension asks the port itself (from the
  background, once a minute and whenever a page looks for the agent). If anything answers there
  — the desktop agent, or another Click'n'Load program — the extension answers nothing and hands
  nothing over.
- `/jdcheck.js` and `/flash` (or `/flash/`) are answered as the agent answers them, from three files the
  extension ships (`src/cnl/`, its only `web_accessible_resources`; Chrome exposes them only under
  its per-session dynamic id, `use_dynamic_url`, so a page cannot probe a fixed extension address
  to detect it). A `POST` or `GET` to
  `/flash/add` or `/flash/addcrypted2` is answered with `success`, and its fields — `crypted`,
  `jk`, `urls`, `passwords`, `package`, `source` — go to `POST /api/v1/capture/click-and-load`
  with the capture token. **`jk` is never run in the browser**: it travels as the string the page
  sent, and the service reads the key out of it or evaluates it in the agent's own sandbox
  (`crates/rd-cnl`). The links land in the LinkGrabber with the package name and the first
  password; a notification says how many, or why rDownloader refused them (a `jk` the sandbox
  refuses is `cnl.jk_refused`). Where the service is set to start Click'n'Load links by itself
  (`click_and_load_autostart`, off by default), the online ones start after their check if this pairing has
  **May download directly**; without it they wait and the notification says so (RD-1730-04). It takes 30 packages a minute, refused ones included; past that
  a notification says so and nothing is sent. The page hears `success` either way, so it learns nothing about
  the decryption.
- **Several packages in a row are one notification** (`src/cnl-notices.js`). The first is told at once. More with
  the same outcome from the same site are counted, and ten seconds after the last one a notification with the
  number of packages takes the first one's place; while they keep coming, once a minute. Packages taken, taken but not allowed to start, waiting
  for a choice and refused, by reason, each have their own. The count is kept in memory: if the browser stops the
  extension's background before then, the first notification stays and the packages are in the LinkGrabber.
- Firefox answers from a blocking `webRequest` listener. Chrome has none outside a policy install,
  so `declarativeNetRequest` session rules redirect the page's requests to the port to the three
  files — only for the allowed sites, and only while nothing answers there — and an observing
  listener reads the form of an add the rules took.
- **Accept Click'n'Load without the desktop agent** in the options switches it off; it is on by
  default and needs the capture token. A page that posts with `fetch()` and a header of its own is
  taken too: the browser hands the extension the `POST` before it would ask the port for permission
  (`OPTIONS`, which an extension cannot answer). Seen in Chromium 160 and Firefox 162 (RD-1690-01).

## Sending a local file

**Send file to rDownloader…** — in the popup, in a page's context menu and in the toolbar
button's own menu — opens a page of the extension with a file picker and a drop area
(RD-1260-11). It is a page and not part of the popup because Firefox closes the popup the moment
a file picker opens. Choose or drop one or several NZBs, torrents, ZIPs of NZBs and link
containers (`.dlc`, `.ccf`, `.rsdf`, `.rdlinks`, `.crawljob`); each goes to
`POST /api/v1/capture/file` like a file from an allowed site, and the whole selection ends in one
notice: how many went over, which were refused and why. A file with any other ending is refused
before it is sent, under the code `capture.file_type_unsupported`, and named in that notice. A
sealed `.rdlinks` cannot be opened this way, since the page asks for no passphrase; import it in
the LinkGrabber. Nothing here needs the desktop agent, so an rDownloader on a NAS takes local
files from the browser alone.

## Widget captchas

A reCAPTCHA, hCaptcha or Cloudflare Turnstile widget is bound to the hoster's domain. The
desktop agent used to open an embedded WebView for it; Turnstile refused that window, measured
twice, so RD-109-11 removed it. The extension is now the only way a person answers one, and it
does so in the browser you already use:

1. Once paired, the extension polls rDownloader every 30 seconds for waiting widgets. A new one
   is announced with a notification and a badge, and listed in the popup.
2. **Answer on the hoster's page** asks the browser for permission for *that page's origin* —
   `https://ddownload.com/*`, not its subdomains and never all sites — opens the hoster's own
   page in a new tab, and injects a small reader once the page has loaded. The reader watches the
   widget's answer field (`cf-turnstile-response`, `g-recaptcha-response` or
   `h-captcha-response`) and changes nothing on the page.
3. You solve the widget as you would on any site. The token is posted to
   `POST /api/v1/capture/captchas/{id}/token`, the tab closes, and the permission is released.
4. Closing the tab without answering declines the captcha; the download fails with
   `captcha.skipped` instead of waiting out its timeout. **Decline** in the popup does the same.
5. **A page that shows no widget at all is reported, not watched** (RD-120-45). The service met
   the widget on a page it fetched as a guest — DDownload's sign-in, say — while this browser is
   signed in there and is sent straight past the form. If none of the three answer fields, no
   widget container and no widget frame has appeared 15 seconds after the page loaded, the reader
   sends `POST /api/v1/capture/captchas/{id}/no-widget` once and stops. The waiting sign-in ends
   with `captcha.page_without_widget`, which names the hoster and the two ways out: take the
   session over (below) or sign out in the browser and test the account again. The tab stays
   open — it is showing you your own signed-in page — and is forgotten, so closing it declines
   nothing. A widget seen once counts as present for good, so one that resets is never reported.

**The tab closing is not the report — the notification is.** A tab closes on a token the server
rejected exactly as it does on one it took, and it closes again when a poll finds the captcha no
longer waiting. So every ending says which hoster it was about and what the server answered:
*accepted*, *could not be handed over* with the reason, *declined*, *rDownloader was not told that
it was declined* with the reason, or *no longer waiting*. The one message the flow will not give
you is a decline it has not seen confirmed (RD-109-23).

The token is never stored, never shown in a notification and never logged, in the extension or
on the server. Nor is anything else about a captcha: tab ids, origin grants and notification ids
live in `storage.session` and, in a browser without it, in the worker's memory — never on disk,
so a browser restart can never make the extension close a tab it did not open. The web
interface's captcha prompt reports whether an extension is connected, because the poll names
itself (`?client=browser_extension`).

## Sharing a session

**Share session for this site with rDownloader** in the page's context menu asks the browser for
the `cookies` permission together with a host permission for that one site, reads the cookies the
browser would send to the page you are looking at, and posts them to rDownloader. The profile
arrives disabled and has to be approved in the web interface; no cookie value is ever shown in a
notification or written to a log.

The browser's prompt is the first thing the click does, before the settings are read: Firefox takes
a permission request only while it handles the click, and the share asked too late until RD-1480-01
— it ended as refused, without a word. An extension that is not paired is therefore asked for as
well; it reads nothing, gives the grant back and says that it has to be paired. A declined prompt
is said in a notification.

Which cookies that is, is a question the browser answers: `cookies.getAll({ url })` returns
exactly what it would send to that address, **including the ones a parent domain set**. That
matters, because a login cookie is usually set on `.hoster.com` while you are on
`www.hoster.com` — reading by domain alone would return everything *below* the host and nothing
above it, and produce a profile that authenticates nobody. Cookies named `__Host-` or `__Secure-`
travel like any other; the prefixes are attribute rules, not a hint that a cookie cannot leave
the browser.

By default the share also covers the site's subdomains, and the permission it asks for says so
(`*://*.hoster.com/*`). A share without them reads only the page's own cookies and asks only for
`*://hoster.com/*` — the option bounds the read it names.

## Handing a session over to an account

Different from the share above, which makes a disabled *domain profile*: this puts a hoster
session on a **provider account**, exactly where cookies typed into the account form go
(RD-120-45). It exists because the service cannot read your browser's cookies, and a sign-in
whose page the browser skips — you are logged in there already — could otherwise only wait.

1. In the web interface, **Take over from browser** on the account (shown only when the
   provider's plugin declares a `cookie_scope`) opens a request. It names the site from that
   scope; nobody types or picks a domain. It waits five minutes.
2. The extension finds it on its next poll (`GET /api/v1/capture/browser-sessions`), announces
   it once, and lists it in the popup with the site and the account's label.
3. **Hand over this session** in the popup is the consent. Its first act is the browser's own
   permission prompt for `cookies` and exactly `https://<scope host>/*`; the consent is recorded
   in the background before the prompt, so a popup the browser closes under the prompt loses
   nothing — click again and it goes through without a second prompt.
4. The background asks the service for the request again and takes the site from **that**
   answer, never from the popup or a page; a consent recorded for another origin is refused. It
   reads the cookies the browser would send to the scope, keeps only those set on the scope's
   host or a domain above it — nothing beside it, below it or elsewhere — and posts them as
   Netscape rows to `POST /api/v1/capture/browser-sessions/{id}` with the capture token, to the
   rDownloader you paired with and nowhere else.
5. `cookies` is removed again right after the read, and the origin too unless it was granted
   before this consent. The web interface shows the session as arrived and checks the account.
   **Decline** tells rDownloader, and the row says so.

The service applies the same domain rule and refuses the whole set if one row is outside the
scope, stores the rows in the vault behind the account's `cookie_ref`, and never echoes them.
A capture token cannot start a request, choose the account or the site, or answer one twice. None
of this is reachable over MCP.

**Why `cookies` stays optional.** Both browsers let `cookies` be an `optional_permissions` entry
and request it at run time together with the origin, from a click. So installing the extension
warns about no cookie access at all, the browser renders the consent itself and names the site,
and the grant does not outlive the read. Asking at install would be a standing grant over every
site's cookies that nobody asked for; the price of asking at run time is one browser prompt per
handover, which is the point.

## Permissions

Requested on installation:

| Permission | Why |
| --- | --- |
| `activeTab` | reading the address of the tab you are on, and only while you use one of the extension's own entries on it — it is what makes "send the current page" work at all |
| `contextMenus`, `storage`, `notifications` | menu entries, saved settings — kept from the extension's own content scripts where the browser can (`storage.local.setAccessLevel`, Chrome) —, success/failure notices |
| `clipboardRead` | the popup's "send links from the clipboard" action |
| `downloads`, `webRequest` | pausing, resuming and *observing* a download so it can be handed over: the method of the request, an allowlist of harmless headers, and the `Content-Disposition`. The one listener that reads a request body is Click'n'Load's, and it sees only requests to `127.0.0.1:9666` and `localhost:9666` |
| host `http://127.0.0.1:9666/*`, `http://localhost:9666/*` | Click'n'Load without the desktop agent: asking whether something answers the port, and seeing a page's requests to it. The Firefox build holds `http://127.0.0.1/*` and `http://localhost/*` instead of this and the 8710 addresses, because Firefox's patterns have no port |
| `alarms`, `scripting` | polling for waiting widget captchas even after the service worker was put to sleep, and injecting the reader into the hoster's page you chose to open |

Requested only when you use the feature, and revocable at any time in the browser:

| Optional permission | Why |
| --- | --- |
| `cookies` | sharing a site's session for **one** origin you pick, or handing a hoster session over to the account that asked for it — the site named by the provider's plugin; never for all sites, and given back after the read. Kept while a site is allowed to hand files over, which reads the cookies for one download address at a time |
| host permissions | reaching an rDownloader server that is not covered by the built-in `http://127.0.0.1:8710/*` and `http://localhost:8710/*`; per captcha, for the one origin of the hoster's page, released again once answered or declined — opening that page to answer a widget captcha; and `*://<host>/*` for each site you allow to hand files over, until you revoke it — which also lets the extension put its two page scripts for files a page builds itself on that site |

The Firefox build additionally carries `webRequestBlocking` and `webRequestFilterResponse`,
which copying a response and answering Click'n'Load take; neither reaches a site without the host
grant above. Chrome's build has neither, and carries `declarativeNetRequestWithHostAccess`
instead: its session rules answer Click'n'Load, show no install warning, and act only where a
host grant exists.

### Firefox's data declaration

Firefox asks every add-on to declare what it sends off the device
(`browser_specific_settings.gecko.data_collection_permissions`, `build.mjs`). Everything goes only
to the rDownloader you configured, but Mozilla's categories do not distinguish a self-hosted
server, so the declaration names what travels:

- **required** — `browsingActivity` (addresses of links, pages and downloads, with referrer and
  user agent), `websiteActivity` (downloads taken over), `websiteContent` (selected text,
  Click'n'Load's encrypted links, key, package name and archive passwords, NZB, torrent and
  container files handed over, the answer of a captcha solved on a hoster's page);
- **optional** — `authenticationInfo`: the login cookies of a session share, a session handover or
  a site's file hand-over. It is asked for in the same click and the same browser prompt as
  `cookies` and the site (`permissions.request({ permissions, origins, data_collection:
  ['authenticationInfo'] })`, `src/data-collection.js`), checked again before every cookie read,
  and given back together with `cookies`. **Without it no cookie leaves Firefox**: the share and
  the handover end as refused, a file hand-over says its consent is incomplete. You can take it
  back in `about:addons` → *Permissions and data*. Chrome has no such category and refuses the
  key, so its build never sends it.

The manifest's `optional_host_permissions` carries `http://*/*` and `https://*/*`. Neither is
granted at install time and neither shows a warning; they are what makes the three per-origin
requests above *legal*, because both browsers refuse `permissions.request({ origins })` for an
origin no manifest pattern covers. Every grant is for one origin at a time and, for a captcha,
released again as soon as the widget is answered or declined.

## Build

```bash
scripts/build-extension.sh               # lint and tests, then builds Chrome and Firefox
scripts/build-extension.sh --skip-tests  # build only
scripts/build-extension.sh --test-only   # lint and unit tests only
```

Both archives carry the repository's `LICENSE`.

The tests are `node --test extension/test/*.test.mjs` and need nothing but Node — no dependency,
no bundler, no browser. `extension/package.json` exists only to say `"type": "module"`, so Node
does not have to guess the module kind from the syntax; without it the run printed a reparse
warning pointing at a `package.json` outside this repository and failed outright on Node 20.

Before the tests the script runs oxlint's default rules over `extension/src` with
`--deny-warnings` (RD-1560-37), as `pnpm run lint` does over `web/src`: a finding fails the run.
oxlint is `web/`'s dev dependency, so the stage needs `pnpm --dir web install`; without it the
script says the lint was skipped and runs the tests. `extension/.oxlintrc.json` holds the one
exception, `no-unused-vars` in `src/cnl/jdcheck.js`, whose `version` is for the page that loads it
and which stays byte for byte the agent's answer. An `export` with no user outside its file is not
kept: the module's constant or helper stays private to it.

`extension/test/fake-browser.mjs` is the fake browser with the browsers' own rules (RD-1480-02):
`fakeBrowser('firefox')` and `fakeBrowser('chrome')` start from the manifest the build writes, take
a permission request only in the click, match patterns as that browser does (`match-patterns.mjs`),
feed `webRequest` listeners by filter and host grant, and carry messages and storage as it does
(`boundary.mjs`: JSON in Chrome). `loadIn` loads a module into one of them, `fake-page.mjs` opens
the popup, the options or the send-file page in a small DOM. Anything about permissions, patterns,
messages or wiring is tested there, in both browsers. `fakes.mjs` is the plain call recorder the
download and captcha flows run over, with their two setup helpers and `pageChrome`, the browser as
a script injected into a page sees it. None of them is named `*.test.mjs`, so the glob above does
not try to run it as a test file.

What the suite covers beyond the pure helpers: the background's wiring — that every listener is
registered while the worker script is first evaluated, which is what Manifest V3 requires, the
context menu, the send with its unconfigured, success and failure branches, the message routing,
and the `extraHeaders` retry Firefox needs — the configuration and translation layer, a real
`build()` into a temporary directory with both manifests parsed again, the four catalogues
against each other *and* against the code that reads them, and the capture contract version
against `crates/rd-core/src/capture.rs`. A browser run with a real Chrome and a real Firefox is
still the acceptance nobody can do from here.

The build writes `artifacts/browser-extensions/chrome` and
`artifacts/browser-extensions/firefox`, plus one ZIP archive per target in the same directory.
The archives are the release artefact — the release workflow uploads them and a store accepts
nothing else — so `zip` and `unzip` are required, a failed archive fails the build instead of
being skipped silently, the closing line says which archives are actually on disk, and the
wrapper checks afterwards that both exist and each contains a `manifest.json`.

## Version

The extension carries the workspace version. `scripts/set-version.sh <X.Y.Z>` writes it to
`manifest.base.json` along with `Cargo.toml` and `web/package.json`, and
`extension/test/build.test.mjs` fails if the two ever drift apart; a Cargo pre-release suffix is
dropped, because a browser manifest version is dot-separated integers only. Extension and service
are only useful as a pair and negotiate a versioned capture contract, so one number for both is
the number that answers "which build is this?".

Before RD-109-17 the manifest said `0.1.0` in every release ever built. The extension had never
been submitted to AMO or the Chrome Web Store — there is no published `0.1.0` for a store to
compare against — so the jump to the workspace version costs nothing and the first submission
starts from 1.0.8.

## Install

- **From the stores**: [Chrome Web Store](https://chromewebstore.google.com/detail/rdownloader/nfdbhbkjnbdnaaekabaochlhgkaafnda),
  listed since 2026-09-29,
  [Microsoft Edge Add-ons](https://microsoftedge.microsoft.com/addons/detail/rdownloader/cedhajncmfngiehikgegfpcagbkddjoo), listed since 2026-10-16,
  and [Firefox Add-ons](https://addons.mozilla.org/addon/rdownloader/), listed since 2026-10-20; a store can trail a release until its review is through. Release Firefox installs
  permanently only what Mozilla signed, which for this extension is the listing.
- **Chrome / Edge, a local build**: `chrome://extensions` → Developer mode → *Load unpacked* → `artifacts/browser-extensions/chrome`.
- **Firefox, a local build**: `about:debugging#/runtime/this-firefox` → *Load Temporary Add-on* →
  `artifacts/browser-extensions/firefox/manifest.json` (gone after a restart; release Firefox installs
  only signed add-ons permanently).

After the GitHub release, the release workflow's `extension-stores` job submits both builds for
review (RD-170-10), for the newest `vX.Y.Z` tag only: `scripts/chrome-webstore.sh publish` uploads
`rdownloader-chrome.zip` to the Chrome Web Store through its API v2, `scripts/firefox-amo.sh
submit` uploads the Firefox build to the AMO listing (`web-ext sign --channel listed`, without
waiting for the review), and `scripts/edge-addons.sh publish` uploads the same Chrome ZIP to
Microsoft Edge Add-ons through its API v1.1 and submits it for certification (RD-190-11). The
Edge Add-ons API cannot report the version it has; a version it has already ends in its
`NoModulesUpdated`, which the script reports as nothing to do. Each first asks its store for the version and leaves one it already has
alone; AMO takes each version number once across the listed and unlisted channels, so a number
Mozilla signed unlisted (1.6.0) never reaches the listing. Without the credentials, or when a
store refuses, the step warns and the release is unaffected; the ZIPs on the release are the
fallback for a submission by hand. Up to 1.6.0 the release carried a Mozilla-signed
`rdownloader-firefox.xpi` (RD-160-07); a listed version is signed only after its review, so
releases after 1.6.0 carry none. CI runs `scripts/firefox-amo.sh lint` — AMO's validator — on every
push, so a manifest Mozilla would refuse fails before a tag.

## Pairing

1. In the rDownloader web interface open **Settings → Clients & API → Browser** and create a capture token
   (shown once).
2. Open the extension options, enter the server URL (e.g. `http://127.0.0.1:8710` or `http://nas.local:8710`)
   and the token, press **Test connection**, then **Save**.

**Which addresses need a permission.** Chrome's manifest holds `http://127.0.0.1:8710/*` and
`http://localhost:8710/*` from the moment the extension is installed, beside the Click'n'Load port.
Every other address — including a loopback one on a different port, such as
`http://127.0.0.1:9000` — is asked for when you press **Save**. Firefox's holds `http://127.0.0.1/*`
and `http://localhost/*`, every port, because it cannot name one; until RD-1480-01 it named the
port, which granted nothing, and rDownloader on this computer was reached in Firefox by the server's
CORS headers alone. "Loopback" is not the rule; what the manifest declares is.
The request is the first thing the click does, with no `permissions.contains` before it: Firefox
takes it only while it handles the click, and it answers true without a prompt for what is
granted already. Chrome is asked for the address with its port, Firefox for the host, because a
match pattern with a port matches nothing there. The Firefox build names its own content security
policy: the default one turns every `http://` request of an add-on into https, and a service on a
trusted LAN often speaks plain http. Until RD-109-24 the options page skipped the request
for any loopback address regardless of port, so such a service had no host permission at all and
worked only because rDownloader answers `Access-Control-Allow-Origin: *` — an undocumented
dependency on a server header, which is now gone. An address the browser cannot parse, such as
an unbracketed `::1`, is named as invalid instead of failing silently.

The extension talks to six groups of routes with the bearer token: `POST /api/v1/capture/batches`
for captured links, `POST /api/v1/capture/click-and-load` for Click'n'Load without the agent, the
`/api/v1/capture/captchas` routes for widget captchas,
`GET /api/v1/capture/ping` for the connection test and the server's version,
`POST /api/v1/capture/cookies` when you share a site's session, and the
`/api/v1/capture/browser-sessions` routes when you hand a session over to an account. The last
two are the ones your cookies travel over, each for the single origin it names. Over plain HTTP the
token is visible on the network; put a reverse proxy with TLS in front of rDownloader for remote
access. The options page says so under the address while it names another machine over `http://`.

Only the extension's own pages may ask the background to send links: `rdownloader:send` checks
the sender like the captcha and handover messages do, so a content script or another extension
cannot push links into the service under this extension's token.

## Supported browsers

Firefox 156 and Chrome 153, and nothing below: the manifests declare those floors
(`strict_min_version`, `minimum_chrome_version`), so an older browser refuses the install rather
than running untested. Raise the constants in `extension/build.mjs` when the supported version
moves; the build's test asserts the manifests against them (RD-109-47).
