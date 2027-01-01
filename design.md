# rDownloader — Design Rules

How the interface looks and behaves. The architecture is not here; the
[handbook](https://github.com/degoya/rDownloader/wiki) describes the product. The document is long:
list its sections with `grep -n '^##' design.md` and read the one you need.

## Frontend and UX Design

### Information Architecture

The SPA has these primary sections:

1. **Downloads:** Package/file list, states, progress, queue actions, statistics, and
   post-processing.
2. **LinkGrabber:** Link, NZB, and torrent review; checks; grouping; and queueing.
3. **Streams:** Immediate recording and persistent channel monitoring.
4. **Statistics & history:** One page, one sidebar entry and the digit `7`, with two tabs
   (RD-1101-05; the owner wanted fewer entries in the navigation). The tabs are the settings
   sub-tabs' shape: `UTabs` in `pill`, the tab in the address as `?tab=` (none for the first, so
   `/stats` stays plain), a push per change, an unknown value shows the first tab; `/history`
   redirects to `/stats?tab=history`. Each tab is a chunk loaded when first shown, and only the
   shown one is mounted. A tab's own controls stand in the tab, not in the navbar, so each tab
   is whole on its own.
   - *Statistics* (first tab): the persistent transfer figures over a chosen range — stat tiles,
     bytes per hour or day as bars, and the range by kind and by provider — plus the metrics
     endpoint. The range switch is a group of pressed buttons beside the tab's heading rather
     than a select: four values, all visible, one click each. Bars, not a line: a bucket is a sum
     over an hour or a day, and a line would invite reading a slope between two sums.
   - *History* (second tab): every package that completed or failed for good, kept after it
     left the queue (RD-1100-04). The audit log's row conventions — filters above, the count of
     the matches, details behind the chevron pair — with paging by "Load more", a row action
     that adds the entry's sources back into the LinkGrabber, *Refresh* beside the introduction,
     and the shared clear control with its count and confirmation beside the list title.
5. **Remote jobs:** The jobs running at a provider — submitted, watched, answered and ended
   here. Beside the subscriptions, not under the accounts: a job somebody has to watch and
   answer is not a setting (RD-110-29).
6. **Audit log:** The append-only record of the security-relevant actions — who acted, from
   where, on what, how it ended. A page of its own rather than a tab of the log viewer, because
   the two lists answer different questions, are kept for different lengths of time, and a
   security surface should not be one click deep inside a diagnostics page (RD-110-03). It
   follows the row conventions like every other list: filters above, "full page" said out loud,
   details behind the chevron pair. The page offers **no destructive control at all** — there is
   no route that could serve one, and a button that suggested otherwise would be a lie in the
   interface; the export sits beside the filters, because the file *is* the filter.
7. **Settings:** Twenty-five directly addressable pages in six rubrics, the same in the
   sidebar and on the entry page at `/settings`: General (General, Interface), Downloads in the
   order a download takes — in, to its folder, after it, at what pace (Hotfolders, LinkGrabber,
   Storage & rules, Post-processing, Bandwidth, Unattended operation), Sources & protocols
   (Services, Accounts, Captcha & solver, Site rules, Usenet, BitTorrent, Media,
   FTP/SFTP/WebDAV), Integrations (Plugins, Tools, Notifications, Clients & API), Network &
   security (Network, Security) and Administration (Backup & restore, System & maintenance, About
   rDownloader). The table is one module, `settingsSections.ts`, and a test holds it to the
   owner's decisions of 2026-09-22 and 2026-10-06 (RD-1120-23: *Services* heads Sources &
   protocols, because its switches turn those protocols on and off; *Desktop client* and *API &
   MCP* are one page, *Clients & API*, whose tabs are Desktop, Browser and API & MCP). *Site
   rules* sits under Sources & protocols by the rubric's own test: a rule decides which services
   rDownloader recognises, which is where the bytes come from, not what happens to the queue
   afterwards (RD-110-08). A page or sub-tab that moves keeps its old address as a redirect
   (`MOVED_SETTINGS_PAGES`) and its search anchors as aliases (`MOVED_SETTINGS_ANCHORS`).

A collapsible, resizable sidebar contains navigation and live badges. A persistent transfer rail
shows global queue state. The captcha dialog and file-drop overlay sit above individual routes
because both may become active on any page; the captcha dialog also lies above every drawer and
modal (an explicit `z-[60]`, RD-1190-17), since a drawer opened later would otherwise cover it. The overlay is a picture of the drop over the whole
page, not a field to pick a file in — that is `UFileUpload` — so it holds no control and takes no
pointer events. The first element in the tab order on every page is a skip link to
`#main-content` (WCAG 2.4.1, `docs/accessibility.md`): a plain `<a href>` styled by `.skip-link`,
not a `ULink`, because it is an in-page jump the browser performs, focus included, and not a route.

At startup, the application moves through Loading → Setup Wizard or Login → Control Room. On an
untouched installation the wizard begins with two ways of the same weight, *Set up from scratch* and
*Restore from a backup* (RD-1720-06): two cards side by side, one below the other on a narrow window.
The restore has no steps bar; each of its views replaces the one before, its heading takes the focus,
and what the backup holds is `RestoreContents`, the same as in the settings' dialog. A second factor a
restore had to leave behind is a notice above every page until a new one is set up. After a
session becomes ready, transfers, the collector, and captchas connect to the event stream; streams
and other initial data are loaded once.

**What moves is read narrowly, what changes is read whole** (RD-1480-18). Progress of a transfer
reads the figures of the rows at work and patches their bytes; the list itself is read again on
what changes a row otherwise (a state, a package, a deletion it referred to), on a hole in the
event stream, after a failed read, after a person's own action, and whenever the figures do not fit
the rows shown — so a missed event never leaves a row stale. The time between two whole reads grows
with the rows (0.4 ms a row, five seconds at most, RD-1650-16): a person's own action and the first
read never wait for it, the figures keep moving meanwhile, and the last state is always read. A hidden tab reads only what it still
shows, the title's rate and count, at most every five seconds, and reads the queue for desktop
notifications when they are on; everything missed is read when it is looked at again. A figure
that only an event can change is announced by one and never polled.

### Visual Language

- **Typography:** IBM Plex Sans Variable for UI and prose, JetBrains Mono Variable for numbers,
  addresses, status details, and eyebrow labels. Below `text-xs` there is one size, `text-2xs`
  (11 px, the `--text-2xs` token in `web/src/assets/main.css`), for metadata lines and small
  badges; no template writes a pixel size of its own (RD-1120-14).
- **Primary color:** `signal`, a custom teal scale from `#edfffd` to `#052f30` — the default colour
  theme.
- **Secondary color:** cyan; **neutral:** slate; **warning:** amber; **error:** a custom `coral`
  scale from `#fff2f1` to `#41110f`.
- **Shape:** A small global radius of `0.3rem`; functional, compact surfaces rather than large
  decorative card radii.
- **Cards are soft cards** (RD-1101-09; the owner: the cards had the page's own colour and only an
  outline). A card on a page — every settings card, the views' cards and framed forms, the
  overview's link cards — is a `UCard`, whose default variant the theme in
  `web/src/uiTheme.ts` sets to `soft`: it stands off the page by its `bg-elevated/50` ground, not
  by a border. A card section is `<UCard as="section">` with its anchor and test id on the root and
  its content in the default slot; layout classes for the content go to `:ui="{ body: … }"`,
  placement classes (`mt-6`, `xl:col-span-2`) stay on the root. A card nested in a card names
  `variant="outline"` (the installed plugins' `PluginCard.vue`), so it stands off its soft parent.
  A card never shrinks below its content: the theme gives its root `overflow-clip` instead of
  `overflow-hidden`, because a hidden overflow lets a card in the panel body's flex column
  collapse, clip what it holds and fall out of the scroll height (RD-1110-17, the audit and log
  filters in 1.10.1); `min-h-fit` does not hold it in Firefox. In a form
  and list layout either one card holds both columns (the settings cards) or each column is a card
  of its own (subscriptions, automations, site rules) — never one column a card and the other
  bare; the heading with its actions and count stands above the list's card, and an empty state
  goes inside it. The logs' and the audit log's entries sit in such a card too, rows divided by
  hairlines. Not cards, and so not soft: rows and the lists themselves (queue rows, table and log
  lists, the torrent file, peer and tracker lists), dashed empty states, inner boxes of a card or a modal
  (previews, code samples, the statistics chart), the row of hairline-divided fact tiles, and the
  sign-in and setup-wizard panels, which float over the signal grid with their own shadow.
- **Motif:** A subtle 28 px signal grid for loading and introductory surfaces; transfer stripes
  indicate activity without replacing text.
- **Themes:** Light and Dark, four families of our own (RD-1750-01, RD-1760-03) — Midnight (deep blue; light:
  a cool blue page), OLED (unlit pixels, cards a step above; light: pure white), Sand (warm paper, brown
  greys; dark: brown) and High contrast (white on black or black on white, strong lines, 7:1) — and
  eleven more. Every family has a light and a dark side: Solarized, Nord,
  Gruvbox, Dracula, Catppuccin, Tokyo Night, Everforest, Rosé Pine, Kanagawa, Ayu and Slate.
  Components use semantic Nuxt UI tokens so that contrast and state meaning survive across themes;
  a colour written into a component would not. `web/src/themes.ts` names each theme with the base,
  light or dark, it builds on. The colours stand in one file, `web/src/assets/designs.json`, whose
  format other programs share; `pnpm --dir web run generate:designs` writes `designs.css` from it and
  works out what the file does not name: the ground above a card, the greys between, a field's
  border. `web/src/assets/themes.css` says what a new theme needs.
- **Choosing a theme** (RD-1750-01): a family stands once in the list, with a strip of its ground,
  cards, text and accent beside its name (`ThemeSwatch.vue`); its brightness — System, Light or
  Dark — is a choice of its own below, kept from one family to the next and never locked: a browser
  that follows the service's theme may still choose it, or leave it to the service as well (the
  first entry then). System follows the operating system in every family. The strip shows the side this machine would take. On the collapsed rail the themes are a
  submenu.
- **Accents** (RD-1240-05, owner 2026-10-10): beside the theme, never instead of it — the theme's own
  (the default; Signal for Light, Dark and the four), Signal, Ocean (blue/slate), Violet
  (violet/zinc), Forest (emerald/stone), Rose (rose/zinc), Amber (amber/stone). An accent is a pair
  of Tailwind scales under `:root[data-palette]`. Light and Dark take both; a theme with its own
  grounds keeps its own greys, so every theme goes with every accent. Light themes take shade 800 of
  whichever primary is in use, dark themes Nuxt UI's 400 (Violet: 300), High contrast 300; a family
  on whose cards that cannot be read takes the next shade that can. Warning and error keep their
  colours with every accent. A family's own accent is painted in the shade that reads as text, on
  solid buttons too; its original colour is in the strip of the list.
- **Where the choice is kept** (RD-1750-01): the service keeps one theme and one accent for every
  browser; a browser may take its own, and *Same as the server* is the first entry of both pickers
  and names what that is. Nothing flashes: `public/theme-boot.js` names both on `<html>` before the
  first paint, the sign-in page and the set-up assistant included.
- **Every colour that carries text passes 4.5:1** (RD-1480-17), on the page, on a card and on a tenth
  of itself — the ground of a `soft` or `subtle` badge, button and notice — in every theme with every
  accent, 7:1 in High contrast; a solid button's label on it as well, and the focus ring, drawn in the full accent, passes
  3:1. The light shades stand in `main.css` under `:root:not(.dark)`, never a bare `:root`, which
  would paint them in dark mode too. A field's border (`border-accented`, grey 500) passes 3:1 and
  its placeholder (`text-dimmed`, the shade of `text-muted`) 4.5:1 on every ground, in every theme
  (RD-1490-09). `contrast.test.ts` works the ratios out from the style sheets,
  so a new theme, accent or shade joins only when it passes.

Queue rows and the LinkGrabber's link rows share one responsive grid of nine named cells. Below
560 px the row is two lines, with the name on the first and the state on the second; from 560 px
it is one line, progress joins at 768 px, and size plus additional metadata at 1280 px. The widths
behind those numbers are measured and recorded under "What a queue row may spend its width on"
below, together with why the subscription rows wrap instead. Numbers use tabular figures to
prevent columns from shifting during live updates.

### Interaction Rules

Bundled plugins are installed by choice, not all at once (RD-160-05). The setup wizard's *Your
services* step, right before the accounts, offers the bundle by service with a category chip row
and a search. An installed service is shown ticked, and a note above the list says that the
services needing no account came with the first start and can be unticked here or switched off
and removed later under Settings → Plugins (RD-180-14). Unticking one removes it on *Continue*,
after one confirmation that names the services and says they stop at the next start; a service a
download still uses stays and is named. The plugin manager's *Catalogue* (RD-1260-02) is the same
list in the same design for every service the release ships and every plugin a repository offers:
installed, available or with an update waiting, a second chip row filters by that state, and each
tile names its origin (bundled, repository, uploaded) in an outline badge. A bundled service
installs on a click; an update and a plugin only a repository offers open the install preview
first. An update that claims more than the installed version says so on its tile: one line per kind
(*New · Links:* …) with the first five entries and *+N* for the rest, never only in a tooltip. The
preview shows a plugin's claims as one row per kind, a kind without an entry left out, and puts the
new ones first in a box of their own (RD-1650-29). It stays add-only; removing there is the installed plugin's own delete. An update never
installs a service nobody chose, and never reinstalls one that was removed.

A click-point or image captcha is answered in the interface; reCAPTCHA v2, hCaptcha and Turnstile are
bound to the hoster's domain, so the interface never draws them: a solver service answers, or the
person in their own browser through the extension.

- Primary actions are state-dependent; mutually invalid actions are not offered together.
- **A state with an end says when it ends, and one click ends it early** (RD-190-20). The timed
  queue pause replaces the global toggle with *Paused until 14:30* — the clock alone within the next
  day, the date as well beyond — the time left in the tooltip, and a click (or `P`) resumes. The
  durations sit in a menu beside the toggle rather than replacing it, so a plain pause stays one
  click. A bandwidth profile switched on by hand says the same way why it is active: *Chosen by the
  schedule*, or *Switched by hand, until …*, with *Back to the schedule* beside it.
- Destructive actions require explicit confirmation.
- Server failures appear localized while retaining stable error codes as the contract.
- Forms expose loading, success, and error states. Self-saving settings areas remain separate from
  the shared settings document. Areas that *fetch* expose the same three, under the rule below.
- Full-page refresh is not the normal update path; SSE or local store updates keep views current.
- **The single-key shortcuts are off until a browser switches them on** (RD-1480-17, owner
  2026-11-25; WCAG 2.1.4): *Keyboard shortcuts* under Interface › *This browser*
  (`shortcutsEnabled.ts`). Off, no key of the catalogue is bound and nothing names one: tooltips,
  `aria-keyshortcuts`, menu hints, the `UKbd` of a confirmation and the tour read it from the
  catalogue or from the switch. A new hint does the same, never a key written beside a control.
  Ctrl/Cmd+K and every component's own keys (Tab, arrows, Enter, Escape) stay as they are.
- Global keyboard shortcuts, numbered in sidebar order: `1` Downloads, `2` LinkGrabber,
  `3` Streams, `4` Subscriptions, `5` Remote jobs, `6` Automation, `7` Statistics & history
  (`H` its History tab), `8` Logs,
  `9` Audit log, `0` Settings, plus `B` sidebar, `N` import, `P` global start/pause (ending a timed pause while one holds), and `?` help. A new navigation entry takes the
  number of its place and renumbers what follows, so the keys keep reading top to bottom. With
  all ten digits taken, an entry added later takes a free letter of its name instead (`H`
  History, RD-1100-04): no view loses the digit people learned, and the catalogue still lists the
  keys in sidebar order. Since the history became the second tab under `7` (RD-1101-05) `H` keeps
  opening it and is listed right after `7`.
  A key that belongs to one page (`K` removes the completed packages, only on Downloads,
  RD-180-17) is still bound in the one catalogue — same guards, listed in the `?` help — and
  the page hands its action in while it is mounted; the key runs that action with its
  confirmation and shows as a `UKbd` hint on the menu item that offers it. Pressed again, the
  same key answers that confirmation (`ConfirmModal`'s `confirmKey`, shown as a `UKbd` on its
  button), so the action never needs the mouse or a Tab to the button. `F` is the indexer
  search from every page: it opens the LinkGrabber's search drawer with the keyboard in its field
  (RD-180-19, RD-1230-02), going to the LinkGrabber first when another page is open (owner,
  2026-10-10; the download list's name search has no key of its own). The drawer hands its action
  in while it is mounted and answers a request left on the way there; the navbar button names the
  key in its tooltip; while the indexer field is disabled the key lands on the
  hint's link to the indexer settings, the one thing there is to do. The
  LinkGrabber hands in its navbar buttons the same way (`A` add links, `E` enqueue all, `W` add
  all paused, `R` delete all; RD-180-23), each doing nothing while its button is disabled. `A` is
  "add" on Downloads too: there it opens the *Direct job* dialog behind the navbar button
  (RD-1220-03).
- **A navbar action is an icon, its name and its key in the tooltip** (RD-1260-06, owner
  2026-10-12). The Downloads and LinkGrabber navbars show every action as an icon button
  (`NavbarAction`): the name is its `aria-label` and its tooltip, and the key that runs it stands
  behind the name in parentheses — *Add links (A)*, *Start all (P)* — also as `aria-keyshortcuts`.
  The key is read from the shortcut catalogue (`withShortcut`, `shortcutKeys` in
  `shortcutDefinitions.ts`), never written beside the button, so a changed binding changes every
  tooltip and menu hint that names it. The main action keeps its colour (*Enqueue all* solid,
  *Start all* the primary soft); a figure or a state (the file count, *Paused until 14:00*) stays
  text and goes first on a narrow navbar; menus behind a button keep their entries and their
  `UKbd` hints.
- **The key that opens a question confirms it; `X` closes every dialog** (owner, 2026-10-02).
  Every confirmation a key can start carries that key as its `confirmKey` — always, not only when
  the key started it, because a click user is not disturbed by a hint. `X` is the one plain key
  that acts *in* a dialog: it sends the `Esc` Reka answers, so it closes the topmost layer that
  `Esc` would close and leaves a dialog that may not be dismissed (the captcha) alone; in a text
  field it is typed, as every plain key is. A dialog therefore never takes a confirm key `x`. The
  guard that holds plain keys back counts a dialog open when `useOverlay()` tracks one or the page
  shows `[role="dialog"][data-state="open"]` — the second covers the dialogs bound with
  `v-model:open`.
- **A list's filter and search live in the address** (RD-190-21). The download list keeps its
  state filter and its name search as `?filter=` and `?q=`: a link opens the list narrowed, a
  reload keeps it, and the default carries no query, so the plain address stays plain. A filter is
  replaced in the address, not pushed — narrowing a list is not a place back should step through
  key by key. A search over what the page already holds filters as you type, a moment after the
  last key; a filter that hides every row says so, with *Reset filter*, instead of the empty
  list's welcome text.
- **A search that costs the other side something is asked, never typed into** (RD-180-19). The
  indexer search belongs to the LinkGrabber, because what it finds is reviewed there, and it is
  always reachable (owner, 2026-10-01): since RD-1230-02 (owner, 2026-10-09) in a `UDrawer` from
  the bottom behind the navbar's *Search indexers* button (its key `F` in the tooltip), so the page shows the
  list rather than a form used now and then. The bottom, as the indexer subscriptions' drawer,
  because the hits are a wide table a side panel would squeeze. The drawer keeps its inputs, hits
  and row states while it is closed (the state lives with the view, not with the drawer's
  content), and it stays open after hits are taken, because the flow is to read, take several
  and page on. The button stays without an indexer — the one exception to the absent-section
  rule below, because it is where somebody looks for the feature. Until an indexer is enabled
  the field is disabled, with a short hint and a link to Settings › Usenet › Indexers that says an
  indexer subscription alone is not searched; the hint waits for the first answer, so it does
  not flash up while the list loads. One
  press of *Search* is one request per indexer, the next page is the next press, and nothing
  searches as you type, polls or retries: an indexer counts requests against a daily limit and
  may cache an answer for minutes. What the server would refuse (a term of one or two
  characters) is refused under the field before anything is sent. Results are a sortable
  `UTable` of title, size, age, category and the password flag — the indexer's name and its
  grab count stay out, the space goes to the title — with a checkbox per hit and an icon-only
  download button per row (`aria-label` and `title` name the hit; pending, done and failed are
  that row's own state). *Add selected* and the row button send through the upload's own
  import, so the hits arrive in the list below like a dropped `.nzb`, and an indexer that
  refused is named in its own warning while the others' hits still show. How a hit's row looks
  is its indexer's list style, chosen where the indexer is defined and never in the result list
  (RD-190-16): *compact*, one line, or *detailed*, which puts the `size-12` thumbnail (or the
  placeholder below) before the title and one cut line of the indexer's metadata under it,
  inside the title column — size, age, category and the button stay where they are in either
  style, and under *all indexers* each row follows its own indexer. A torrent hit (Torznab,
  RD-1100-03) carries an outlined *Torrent* badge and its swarm, seeders up and leechers down,
  in the same title cell. The search type (free, TV series, film) offers only what the chosen
  indexers say they answer: their `t=caps` are asked when the type menu first opens, never on
  mount, a type none of them answers is switched off once the answers are in, and of the chosen
  type's ids only those one of them takes are shown, in a row of their own under the form.
- **One search reaches every view and every setting** (RD-170-15): Nuxt UI's `UDashboardSearch`
  — the command palette in a modal — on Ctrl/Cmd+K from anywhere, text fields included, on `/`
  outside them, and on the search button at the top of the sidebar (an icon with a tooltip on
  the rail). Its groups are *Go to* (the main views, each with its digit), *Settings pages* and
  *Settings* (cards and fields, the page named beside each). It matches in the interface
  language on title, description, translated synonyms and names that are the same in every
  language (ntfy, rclone, S3). Choosing a setting opens its page — and sub-tab — scrolls the
  card or field to the middle and outlines it for two seconds, still under reduced motion; a
  field takes the focus, a card does not. What it finds is a declarative table beside the
  settings sections (`web/src/settingsSearch.ts`) and a `data-settings-anchor` on the element,
  never a scrape of the rendered page: a page not mounted has nothing to scrape. A new settings
  page fails a test until it has its row; a new card is found once it has an anchor and a row.
  The queue is the exception that cannot be a table (RD-1240-14): from two characters on, a moment
  after the last key, the server is asked for the packages and files whose name holds the text, at
  most eight of each, and they follow *Go to* as *Packages* and *Downloads* — a file with its
  package as the suffix, both groups exempt from the palette's own fuzzy filter, because the server
  matched them already. Choosing one opens the download list with `?reveal=package:<id>` or
  `file:<id>` (`useQueueReveal.ts`): the file's package opens, a filter or search that hides the
  row is lifted, the row takes the keyboard, and the address forgets `reveal`.
- **A settings page with more than five cards is split into sub-tabs** (RD-180-15; the owner:
  "put its parts into separate tabs so it's clearer … so everything stays clear even as settings
  grow"). Count what a reader scrolls past: every card once, cards side by side each
  once, a row of tiles once, and a form-and-list editor (`FormListLayout`) twice — two cards
  beside each other, one above the other on a narrow screen. Five or fewer stay one scroll; the
  sixth card is the moment to split, not the tenth. The tabs are topics a reader comes with —
  *what is installed*, *what can be added*, *whom this machine trusts* — never "more" or
  "advanced"; three to five of them, because a tab bar divides one line (the chip-row rule
  below), or two where the page has two subjects (*Usenet*: servers and indexers; *Accounts*:
  provider accounts and site logins; *Network*: proxies and reconnect, RD-1120-23), and every tab
  at least one real card. A page with fewer cards splits too when one of its subjects is long and
  read apart from the rest (RD-1160-01; owner, 2026-10-07: the delivery history under the forms,
  the license list under the build). Cards move with their order kept and are not
  rewritten; the page header stays above the tabs and the navbar keeps the page's name. The
  shape is the routing page's since RD-170-15: `UTabs` in `pill` variant, `:unmount-on-hide="false"`
  so every tab's data loads once and the search's anchors exist, the tab's name in the address as
  `?tab=` (none for the first tab, so the plain address stays plain; an unknown name shows the
  first tab), a push per change so back and forward walk the tabs. Every settings page, with
  sub-tabs or without, is drawn by `components/settings/SettingsPage.vue` (RD-1560-36): the
  header, the one `UTabs` block, 24 px between them, and slots for the header's buttons
  (`#actions`), a line under the header text (`#intro`) and alerts above the tabs (`#notices`);
  a page does not write its own tab bar. A bar wider than its page
  scrolls sideways with every tab at its full name (RD-1240-33, the `tabs` entry of
  `web/src/uiTheme.ts`, so every pill bar does it): squeezed to share a phone's width the names
  became "E", "Re…" and "Status & Li…", which tell nobody where a tab leads. A count that should not wait
  unseen — installed plugins, waiting updates, the routing lists — goes into the tab's badge.
  The save bar shows only under a tab that edits the settings document — and under every such
  tab: System had none until RD-180-15, and its fields were saved only by another page's button.
  Until the document is loaded, a tab that edits it or shows its values waits with the failure,
  *Retry* and the tab bar above; the page's self-saving tabs stay usable (RA-WEB-05). A tab — or a
  page without tabs — that saves its own lists and carries one card of the document (`documentCard`,
  RD-1120-21: the storage capacity beside the storage roots, the admin login beside the password,
  the NNTP limits under the Usenet servers, the limits beside the bandwidth status) does not wait:
  that card alone shows the document's state and *Retry* (`SettingsDocumentGate`), and the save
  bar is under it once the document is there. The tables are
  `SETTINGS_SUB_TABS` in `settingsSections.ts` and `useSettingsSubTab`; the search entries name
  their tab, and a test holds each entry to the tab slot its anchor is actually rendered in. As
  of 1.16: Storage & rules, Bandwidth, Accounts, Usenet, Plugins, Clients & API, Network, Security
  and System have tabs, and since RD-1160-01 Notifications (*Targets & rules* | *History*),
  Backup & restore (*Configuration* | *Full backup* | *Restore*) and About (*About* | *Licenses*).
  Below six cards, a page whose cards are separate services is split by service too (RD-1160-01;
  owner, 2026-10-07): *FTP, SFTP, WebDAV & S3* (*FTP, SFTP & WebDAV*, *S3*) and *Media, galleries
  & streams* (*Media*, *Galleries*, *Streams*), each service's *off* notice on its own tab.
  And a page of a few cards each a subject of its own splits by subject (RD-1240-26; owner,
  2026-10-10): *LinkGrabber* (*General* with the switches for every link — mirrors and
  duplicates in the history among them — and the one that starts Click'n'Load links, *Blocklist*, *Containers*, *LinkFilter*; the general switches first
  because they apply to every link, the rule's one exception to the kept order), *Interface*
  (*This browser* | *Display*), *Post-processing* (*Unpacking* | *Repair & cleanup* | *Package
  names* | *Malware scan (ClamAV)* | *Scripts & upload*: the malware scan and the package names
  each a tab, as the owner asked; the rest in the order a package meets it, scripts and upload
  sharing the end of the chain to stay at five) and *Tools* (*Status* | *Paths* | *Managed tools*: see what was found, say where to look,
  let the service install). A card that mixed two subjects is split along them (the pipeline card
  into one per tab, the vendor folder from the managed-tools switches). A tab without a field of
  the document — *This browser*, which saves as it is chosen, the self-saving *LinkFilter*, the
  tool *Status* — has no save bar and does not wait for it.
- **Unsaved settings are not lost without a question** (RD-180-16; owner, 2026-09-30). A view
  with a save bar knows when what is on screen differs from what was last loaded or saved, and
  `useUnsavedGuard` asks before that is lost: leaving the route asks in the app's confirmation —
  *Discard* (destructive) leaves, *Cancel* stays with the edits — and closing or reloading the
  browser tab gets the browser's own question, the only one a page may raise there. It asks only
  where edits are really lost: the settings pages and their sub-tabs share one document in one
  mounted view, so moving between them asks nothing; a form a page holds for itself (the captcha
  card, the proxy form) asks when its page is left. A clean view, and a view just saved, never
  asks. Forms that save each entry themselves carry no save bar, and of them the ones where a
  half-typed entry is costly ask too: a new subscription and an open automation draft
  (`useFormBaseline` tells them what changed since the form was last filled; RD-1120-15).
- **A change made elsewhere never costs unsaved input** (RD-1480-07). The settings page sends the
  fields that changed and follows `settings.changed`: the stored document is laid under the form,
  what is not saved yet stays. A notice above the save bar says so (*info*, closable); a field both
  sides changed is named there (*warning*) with *Use the values from there*, and saving keeps this
  page's value. A card that saves itself and the page's own saves raise no notice
  (`useSettingsDraft`, `utils/settingsMerge.ts`).
- The UI is fully translated into English, German, French, and Spanish. Plugin messages are merged
  into the same locale namespace at runtime. Languages come from `web/src/locales/languages.json`;
  the picker names each in its own language (*Deutsch*, *Français*), and one still being
  translated is marked *(in progress)* in the reader's language and shows English for each
  string it lacks — never a raw key. Only a complete language is chosen from the browser's
  languages; an unfinished one has to be picked (RD-1100-09).
- **German says "du", French "vous", Spanish "tú"** — as the website does (owner, 2026-09-27):
  an open-source tool, not a business form. German is lower-case *du*, *dein*, imperatives in the
  du form (*Klicke*, *Prüfe*), never *Sie*/*Ihnen*/*Ihr*; "sie" in the third person stays. One
  exception: the website's German privacy page (`app/components/legal/privacy/De.vue` in the
  website repository) is a legal text and keeps *Sie*, and a section added to it is written with
  *Sie* too (owner, 2026-10-08 and 2026-10-12) — a brief that touches it says so. Tests
  over the web, extension and plugin catalogues fail on a formal address, with a short list of
  third-person sentence starts ("Sie laufen …"). French and Spanish hold to theirs throughout
  (owner, 2026-10-02): French *Saisissez*, *votre*, never *Saisis*, *ton*; Spanish *Introduce*,
  *tu*, never *Introduzca*, *usted*. Their sibling tests (`frenchSpanishAddress.test.ts` and its
  extension and plugin twins) catch the forms that only ever address the reader — French "tu"
  pronouns and hyphenated "tu" imperatives, Spanish *usted*, reflexive *-ese* imperatives and a
  list of formal imperatives at a clause start — and list a misread sentence by key and phrase.
  A French form that is both an imperative and a third person (*vérifie*, *choisis*) is read against
  the English string: where English commands, French says *Vérifiez* (RD-1480-15).
- **A technical term stays English where the language's IT usage keeps it** (owner, 2026-10-02):
  *Stream*, *Plugin*, *Token*, *Proxy*, *Cookie*, *Hash*, *Seed/Seeding*, *Tracker*, *Hoster*,
  *Webhook*, *Endpoint*, *Header* — a German "Stromtransformation" for a stream transform reads
  as electrical current. The owner's choices: German *Backup* (never *Sicherung*; *Voll-Backup*,
  *Backup-Ziel*), *Mirror* (never *Spiegel*), *Tresor* (never *Vault* or *Secret-Store*, as in
  password managers), *Konto/Konten* (never *Account*; *Providerkonto*, *Premium-Konto*),
  *Passwort* (never *Kennwort*), *Speicherort* for a storage root (never *Storage-Root*;
  *Standard-Speicherort*) and *Gratis/Direkt* for a download without an account (1.9.0;
  *Gratis-Downloads* in a sentence). Settled since by the majority of the catalogue (RD-1480-15):
  German *API-Schlüssel* (never *API-Key*), *Browser-Erweiterung*, *Automation* (never
  *Automatisierung*), *Abo/Abos* (never *Abonnement*), *Downloadliste* and *das Token*; French
  *clé d’accès* (never *passkey*) and *clé API* (never *clé d’API*); Spanish *clave de acceso*
  (never *passkey*), *posprocesado* (never *posprocesamiento*), *multimedia* (never *medios*) and
  *hoster* (never *alojamiento* or *servidor* for one). `web/src/i18n/terms.test.ts` holds the words
  a test can recognise;
  Spanish *seeding* and *Seeders*, *suma de verificación* (never *suma de comprobación*) and
  *stream de eventos* where an event stream is named (French keeps *flux d'événements*). Ordinary words
  are translated, and a native word that is genuinely the standard one stays (de
  *Warteschlange*, fr *jeton*, *point de terminaison*, *indexeur*, es *indexador*). Whichever a
  language chose, it uses that one everywhere: one term per concept per language, never *Queue*
  in one view and *Warteschlange* in the next; a search keyword may still name the other word as
  a synonym. Protocol, product and format names (Newznab, SABnzbd, yt-dlp, PAR2, WebDAV, S3,
  NZB, JSON …) are never translated.
- **Quotation marks are the language's own** (RD-1480-15): German „…“, English “…”, French « … »,
  Spanish «…», always in pairs. A straight `"` stands only where it is the thing named (a quoted
  argument, an attribute); `terms.test.ts` lists those.
- **French typography** (RD-1480-15): U+202F before `;`, `!` and `?`, U+00A0 before `:` and inside
  `« »`, and the apostrophe ’. Placeholders, code, addresses and foreign formats keep theirs.
  `scripts/i18n-key.sh` writes a French value that way whatever was typed;
  `python3 scripts/lib/fr_typography.py` puts right what came otherwise (a merge, an edit by hand),
  and `frenchTypography.test.ts` holds it.
- **A menu path is written `Settings → page → tab`**, in the labels of today, with `→` and no other
  sign, and starts at *Settings* (RD-1480-15). `menuPaths.test.ts` reads every one against the pages
  and tabs, so a renamed page names the sentences to change.
- **A counted sentence has both forms** (RD-1480-15): `{count}` with a piped plural in every
  language, `{count}` in each form, never "file(s)". The caller passes the number: as a numeric
  `count`, or as the third parameter of `t` where the count is formatted text or named otherwise.
  Two counts in one sentence, or a server code whose count arrives under another name, take the
  neutral form: "Sessions ended: {sessions_ended}." (`pluralForms.test.ts`).
- Settings navigation follows stable task groups rather than an alphabetical order that changes
  with the selected language. Group labels are headings, never expandable detours: every settings
  page remains one click away after Settings is open, including in the collapsed sidebar popover.
- **A settings page sits where somebody looks for it, and the rubric says what that is.** The
  six rubrics are subjects, not containers of convenience: *Downloads* is what happens to the
  queue, *Sources & protocols* is where the bytes come from, *Integrations* is what the service
  talks to, *Network & security* is the way in and out. A card goes on the page whose subject it
  is, never on the page that happened to have room — tools were under Interface, quiet hours
  under Bandwidth, the captcha solver under Network, and each of them was found by scrolling
  rather than by looking (RD-110-29), and so were the LinkGrabber's blocklist under Storage &
  rules, the site logins under Network and two display switches beside the blocklist, until they
  went to *LinkGrabber*, *Accounts* and *Interface* (RD-1120-23). The same holds for a single
  field (RD-1120-21; owner, 2026-10-06): *General* is the queue and its retries — parallel files,
  chunks, connections per host, retries, automatic removal, SHA-256; a field whose topic has a
  page of its own goes there, beside what it overrides or is measured against — the admin login
  on *Security* beside the password, the UI port with the reverse proxy and external address,
  the global storage capacity beside the storage roots, the NNTP limits under the Usenet servers,
  the speed and upload limits on *Bandwidth* before the profiles that overlay them — and its
  search anchor stays an alias, so an old link still lands on it. A heading that says where a value
  is kept stands only over what is kept there: *This browser only* covers language, theme, accent
  colour, browser notifications and *Push on this device* (RD-1240-13), not the display settings
  every browser shares, which are a card of their own. A per-browser switch that this browser
  cannot honour — push off a secure context, or in a browser without it — stays visible, off and
  disabled, and says why in its description (*open rDownloader over https*): the reader learns
  what to change, where a missing switch would leave them looking for the feature. Its choice of
  events appears only while it is on. A new setting first asks which of the six it belongs to;
  a setting that fits none is a sign the rubric is missing, not that one should be stretched.
- **Settings that work together point at each other** (RD-1120-23). Where a setting on one page
  only makes sense with one on another — the torrent upload limit and the global one, a proxy
  picker and the proxy profiles, quiet hours and the bandwidth schedule, the backup destinations
  and the S3 profiles — each carries one line under it: *See also* and a link that names the page
  and the card, `Network › Proxy profiles`. It is `SettingsCrossLink`, and it names the target by
  its search anchor, never by a path: the anchor's row in `settingsSearch.ts` says where the card
  is, so a card that moves takes every link along, and a test fails on a link to an anchor that
  is gone. Following it opens the page and tab and outlines the target as the search does. Where
  one value was set in two places, it is set in one and the other place links there — every
  program path is on *Tools › Custom paths*, and the cards of the services that run them say
  *Program path under* that card.
- **A switched-off service says so on its own page** (RD-1120-23). While BitTorrent, Usenet,
  media, galleries, recordings or remote transfers are off under *Services*, the page that sets
  them up opens with a warning `UAlert` (`SettingsServiceOffAlert`) whose action leads to the
  switch; the page stays editable, because its settings apply once the service is back on.
- **The settings open on an overview, not on a page.** `/settings` shows one card per page under
  its rubric, in the sidebar's order, each carrying the page's own title and description — the
  same header the page then opens with — and each a link, so the keyboard reaches the cards the
  way it reaches the sidebar. The overview reads the same table the sidebar reads; there is no
  second list to drift. What it does not do: hold settings itself, or promote a page above the
  others. A redirect to one page, as `/settings` used to be, makes the way into the settings
  lead to a status page with sixteen siblings hidden behind a sidebar group.
- **Every settings page opens with the same header, and a test counts it.** One `SectionHeader`
  at `level="page"`, eyebrow, title and one sentence, before anything else; the sentence is the
  one the overview card shows. A page without it — the desktop page had a bare paragraph, the
  security page nothing — reads as a fragment of another page.
- **A measured figure that cannot be measured shows nothing.** Estimates — the remaining time is
  the first of them — print no placeholder, no `∞` and no "calculating…" when the inputs are
  missing. The field is simply empty, and any caption beside it says what the neighbouring figure
  does include rather than letting it count things silently. An estimate the interface cannot
  stand behind is worse than an absent one, because a reader cannot tell the two apart.
- **The browser tab is a status line, and exactly one place writes it.** While transfers are
  running the title reads `<rate> · <count> active · rDownloader`, rate first because a narrow
  tab shows only its first characters; at rest it is the application name alone. It is derived
  from the shared stores in a single composable called once from `App.vue`, never per view — two
  writers would fight on every route change — and the rule above applies to it: a rate that is
  not a usable figure is left out rather than printed as a placeholder. The whole behaviour is
  one switch in Interface settings, because a title that keeps changing is a distraction for
  some people and that is not arguable.
- **The tray line is the same status line under a different constraint.** The desktop agent's menu
  entry and tooltip read `<counts> · <progress> · <rate> · <remaining> left`, widest context
  first because the line is read whole rather than truncated from the left. Rate and remaining
  time come from the service, never from the agent's own arithmetic, and they stand or fall
  together: both only while something is actually running, because either one beside a resting
  queue reads as motion. The rule two bullets up applies unchanged — an estimate the service
  cannot stand behind leaves the segment out. Untranslated, because the agent carries no
  catalogue (RD-092-05). Where the surface has a hard buffer, as the Windows tooltip does at 128
  characters, the line is cut to fit rather than trusted to be short; the menu entry, which has
  no such buffer, keeps it whole.
- **The sidebar collapses to an icon rail, and the way back out stays on screen.** The switch is
  Nuxt UI's own `UDashboardSidebarCollapse` in the sidebar header, not a second mechanism beside
  it, and `0` does the same from the keyboard. The rail is 64 px wide and its header keeps
  32 px between the paddings: one control, which the 32 px logo would fill by itself. So on
  the rail the logo *is* the switch — the mark as the button's face, the panel icon hidden —
  rather than the wordmark yielding the place and leaving the rail without the application's
  own mark (RD-110-32). A control that hides itself when used leaves the reader with a strip
  of icons and no stated way back, and a logo that is a button states it: the tooltip and the
  accessible name say *Expand sidebar*. It is the same element in both states, so the focus of
  whoever pressed it stays on it. The switch is named for the state it would produce —
  *Collapse sidebar* while open, *Expand sidebar* while collapsed — in all four languages. The
  choice belongs to the session and survives every route change; below the large breakpoint
  the sidebar is a drawer and the switch is not shown (RD-109-31). At the foot of the rail,
  language and theme — two selects while expanded, one per row, because side by side each kept
  20–30 px for its value (RD-120-53) — are one menu behind a gear
  (`i-lucide-settings-2`, not the navigation's settings icon: this is not the settings page),
  named for both, *Language and theme*, never for one of them. The footer takes the sidebar's
  width in both states — its separator and selects run where the navigation's separator runs —
  and on the rail the connection dot and the sign-out button stack, since side by side they need
  56 of the 32 px between the paddings (RD-120-61). The running version closes the footer under
  them, short on the rail, a link to *About* (RD-1250-06). The dot says what is true: green and
  pulsing beside the endpoint while the service answers, red with *Connection to the service
  lost* in place of the endpoint once the event stream broke off or a request got no answer for
  1.5 s, with one warning toast for the outage that goes when the service is back; the same
  return clears a *service could not be reached* alert, and a view whose code could not be
  fetched meanwhile says so in a toast and is loaded once the service answers (1.9.0). A page
  whose build is not the service's version — one left open across an update — says so in one
  persistent info toast *New version available — reload* with a *Reload* button, checked on start
  and on every reopened event stream; it never reloads by itself, since a half-filled form would be
  lost (RD-1120-16). That toast is about the page, not a release: a newer version is announced in the same
  footer, above language and theme, and on the update page alone besides: nothing while there is
  none, one soft button *Version X available* while there is (an icon with a tooltip on the rail),
  opening a dialog with the notes and the download or the package manager's command to copy —
  never a banner over other content, never a toast (RD-180-01). **An available update** on the
  update page (*System & maintenance › Updates*) is a primary `UAlert` at the top of the card, not
  a badge: *Version X is available*, the release date, the first three points of the notes and
  the actions by how the installation is installed — *Install and restart* (primary) and
  *Download* where it installs itself, the download where it is replaced by hand, the command to
  copy where a package manager owns it, and *What's new* for the dialog; the same confirmation
  and the same second question for running downloads as the dialog, and a started install opens
  the dialog to follow it. Without one the card stays quiet with *You have the newest version*,
  and how the last update ended is shown only while it fits the running version (RD-1150-01).
  Where the installation installs itself,
  the dialog's *Download* fetches the version in the background with its progress in the dialog,
  *Install and restart* uses that file, and the browser's download is a small *Download manually*
  link; a failed install shows its reason with *Try again*, and a service that never comes back
  ends the wait with what to do — the dialog never waits without an end (RD-180-02, owner
  2026-10-01). **A pending restart** (RD-1240-32) — a plugin change that runs only from the next
  start — is a soft warning button *Restart pending* in the same footer below the update notice
  (an icon on the rail), leading to the update page, where a warning `UAlert` at the top of the
  card lists the reasons in words, says how this installation comes back (by itself, by systemd,
  by the container's restart policy — or by hand) and carries *Restart now*; a plugin message that
  says "restart to apply" carries the same action. Running downloads are one confirmation, never a
  silent stop. A restart the page asked for shows *Restarting …* in both places and reloads the
  page once another process answers — the person asked for exactly that, unlike the version toast
  above, which never reloads by itself — and ends the wait after five minutes with what to do. The open sidebar is a share of
  the window (15 %, dragged between 14 and 21 %) with a floor of 15rem, 240 px: at 15 % of
  1280 px it was 192 px and cut the application's name, "Téléchargements" and "Entfernte
  Aufträge". Its header carries the logo and the name and nothing under them; the tagline that
  stood there needed up to 223 px of 117 and was removed by the owner's decision (RD-120-53).
  Navigation labels wrap rather than being cut, which only the settings pages' longer names ever
  need.
- **On a settings page the settings group is open and highlighted, and the navbar names the
  page.** The group opens whenever a settings route is entered — not once when the shell mounts,
  which happens before the first route resolves — and a reader who closes it keeps it closed.
  The entry is marked active on every settings page, because the pages are routes of their own
  and the router would not. The navbar title is the page's sidebar label, as every other view's
  title is its own; only the overview at `/settings` says *Settings* (RD-120-53).
- **What a choice governs stands after the choice.** A control that decides which fields exist,
  which of them are required, or what a field is called belongs directly above all of them — and
  it is already answered when the form opens, with the first option its subject offers, rather
  than starting blank. A form filled from the top down must never ask three questions before the
  one that decides whether those questions exist. The account form did exactly that: sign-in
  method came after display name, username and connection route, no method was selected at all,
  and the secret field beneath therefore read *DDownload password or API key* — one box for two
  answers. A label naming two possible answers is the symptom; the cure is the order and the
  preselection, not a longer label (RD-109-35).
- **A name the application chose may still improve; a name a person chose is final.** Intake has
  to name a package before anything is known about it, and for a single link whose address offers
  nothing it can only fall back to the hoster. Such a name is a placeholder, and the interface is
  allowed to replace it the moment something better arrives — the file name a resolver or a check
  reports — without asking, because nobody chose the name being replaced. The moment a person
  types one, or a container or a common stem supplies one, it stands: it is never overwritten by
  a later discovery, and changing it is a deliberate action with its own confirmation. The test
  is the origin of the current name, never its quality. Where such an automatic rename also moves
  data, it happens before the data exists rather than afterwards, and a destination that is
  already occupied stops the rename instead of merging into it (RD-109-45).
- **A click in a picture is an answer, and answering is a separate step from aiming.** A
  click-point captcha is answered by clicking the picture, and a wrong spot is a wrong answer
  that fails the download — so the first click only marks, a later click moves the mark, and
  the same *Send answer* button that sends typed text sends the mark. The interface says where
  the mark is, in the picture's own pixels, and the mark is drawn as a share of the picture so
  it stays put when the dialog scales the image. Nothing is ever sent on the click itself. The
  picture is a `<button>` with a name, because a click handler on a plain element is out of
  reach for a keyboard (`docs/accessibility.md`): the arrow keys move the mark one pixel, ten
  with `Shift`, starting from the centre of the picture, the position beneath it is a
  `role="status"` line so a screen reader hears where the mark went, and `Enter` or `Space`
  sends it — the same route the button offers, never a shortcut past it (RD-110-15).
- **A credential from the browser takes two consents, in two places, and the service names the
  site.** The service cannot read a browser's cookies, so an account's session at its provider
  comes from the extension (RD-120-45). The person asks for it at the account in the web
  interface (*Take over from browser*, shown only where an installed plugin declares a
  `cookie_scope`); the request waits there with a line that says where to answer it and a way
  to withdraw it. The extension then shows the request in its popup — site and account named —
  with *Hand over* and *Decline*, and the click on *Hand over* is the second consent and the
  gesture for the browser's own permission prompt for `cookies` and that one origin. The site is
  never typed, picked or read off a page: it is the plugin's scope, carried by the request. The
  outcome comes back to the row (arrived and checked, declined, expired), and the grant is given
  back in the browser. A capture token alone can therefore not start a handover, choose an
  account or widen a domain — it can only answer what a person asked for, once. A sign-in that
  cannot finish because the browser is signed in already says so and names this way out, rather
  than waiting out a timeout in silence.
- **A sign-in with a code stays on its account row until it ends.** The address (a link the
  person follows, never opened for them), the code, a live status saying that rDownloader keeps
  checking in the background, and the code's expiry stay visible while the service waits —
  through a list refresh, a read that did not answer and a page reload, which reads the running
  flow back. Only the end replaces them: signed in, refused, expired or cancelled. *Connect* is
  not offered while a sign-in runs, and pressing it on a stale page shows the running one: a new
  code would make the one being typed worthless (RD-150-09).

### Fetching, Empty, and Failed

An area that fetches its data is in exactly one of three states, and it says which one. Until
1.0.4 it said none of them: the list was empty while the request was in flight, so the empty state
rendered — "no accounts", "no downloads", "no subscriptions" — and if the request failed the list
stayed empty, so the same sentence rendered again. Both are false statements. The second is the
worse one, because it turns a server failure into "nothing there" and gives the reader nothing to
act on.

- **Loading.** While the first fetch is outstanding, the area shows the 28 px signal grid named
  under Visual Language, with pulse bars standing in for the rows that are coming, and the word
  for loading beneath them. The grid is the motif for loading surfaces; this is where it is used
  during a fetch rather than only on introductory screens. The **first** fetch is meant
  literally: a later refresh never re-enters this surface. Lists refresh on state events, poll
  timers and after every write, and an area that re-enters loading on each of them replaces its
  empty state with the skeleton for a few milliseconds at a time — a flicker the reader sees
  precisely because nothing renders here once there is content (RD-106-19). The flag a view
  binds therefore describes the first fetch; the per-refresh flag belongs on the buttons that
  triggered the work.
- **Failed.** A fetch that did not arrive shows its localized message in an error frame, with
  `role="alert"`. Where the view already raises the failure in an alert of its own — the queue,
  the collector, subscriptions and automations all read a store `error` — the empty state simply
  retracts and the alert is the single statement. Either way the failure never degrades into the
  empty state. Where nothing else on the page would send the same request again — a section that
  fetches only when it is opened, like one subscription's hits in the LinkGrabber's review box —
  the failure carries a single quiet button beside it that repeats exactly that read, labelled
  `common.actions.retry`. Not everywhere: an area that refreshes on events or a timer asks again
  by itself, and a button that duplicates that is one more thing to ignore.
- **Empty.** The empty state appears only once the fetch has settled and the result really is
  empty. `v-if="!items.length"` on its own is not enough, and is the shape this rule replaces.
- **Content.** With rows to show, none of the three renders.

**A lapsed session is not a failed fetch.** A request refused with `auth.session_required` means
the sign-in ran out — the idle limit, the maximum lifetime (RD-130-09), or a sign-out from another
browser — and no area can do anything about that. `web/src/api/client.ts` notices the code on
every response and the session store returns the whole interface to the sign-in screen, which
says in a warning frame that the sign-in expired. The area that asked never shows it as its own
failure. The code is the signal, not the status: a wrong password at the sign-in is a `401` too.

A secondary section for a subject that does not exist at all is a fourth case, and it is absent
rather than empty: no frame, no heading, no button. The three states above describe an area whose
subject the reader has — a queue, a link list, an account list — where "nothing here yet" is the
answer to a question they asked. A box for a feature nobody has set up asks the question for them
and then answers it, which is how the indexer box came to sit under every LinkGrabber list saying
that no indexer subscription was set up (RD-107-12). The condition is the subject's existence, not
the emptiness of its result, and it follows the loading rule above: absent while the first fetch is
outstanding, so the section does not appear and vanish again. The LinkGrabber's indexer search is the one
exception (owner, 2026-10-01): its button is where the feature is looked for, so it stays, and the
drawer behind it shows the field disabled with a hint that leads to the settings (RD-180-19,
RD-1230-02).

Skeleton or indicator follows from whether the shape of the content is predictable. A list of rows
gets bars in the shape of rows; a single figure or a status line that has no predictable shape gets
the wording alone. Either way the surface occupies roughly the space the content will, so the page
does not jump when it arrives.

`DataState.vue` implements all three and wraps the place where the empty state used to sit
unconditionally; `useFetchState()` holds the `loading` / `loadError` pair behind it, with `loading`
starting `true` — a component that fetches on mount is loading from its first render, not from the
moment its handler runs. Where a store already carries the flag for its own fetch
(`transfers`, `collector`, `subscriptions`), the view reads that flag instead of keeping a second
copy. The reference implementations are `SettingsAuthProfilesCard` and
`SettingsRemoteCredentialsCard`, which held this shape in their composables before it had a name,
and `StreamsView`, whose comment spells out why a section waits for `!loading`.

**A picker whose options are on their way is not drawn.** An empty `USelect` reads as "there is
nothing to choose", which is the empty state's sentence spoken during the fetch. Until the options
have arrived — and until every list they are filtered from has, since the accounts and the
providers they are matched against are two requests — the place shows `DataState` loading with a
`label` that names what is being waited for ("reading which of your accounts can take a job"),
not the generic word: the reader is looking for a control, and the label says why it is not there
yet. The remote-job form is the reference (RD-120-51); its first open after a start used to show
the empty picker for as long as the server took to compile every plugin.

### One Notification per Moment

A desktop notification is an interruption, and the same news on two surfaces is two (RD-1260-04).
Each moment has one surface: what push sends to this browser stays with push, links arriving
stay with a running desktop agent and come from the tab only without one — except what the
browser extension handed over, which the extension announces itself and neither the agent nor the
tab repeats (RD-1270-05) — and of several open
tabs only the one holding the leader lock (`navigator.locks`) notifies. A message names a `tag`
— per package, per status such as "queue finished" — so a later one replaces it rather than
stacking. A notification reports a transition, not a state: a package that failed, once its files
are settled and with how many; a countdown that started and the one that was cancelled, never a
tick of it; a captcha that started waiting and the last one that ran out, not each answer. Quiet
hours hold every surface back, and their end is one summary that names the first few and counts
the rest (`desktopNotifier.ts`, `rd_notify::quiet_summary`).

### Handing Over Several Files

Where a form takes files one at a time for the server, it takes several at once too — chosen with
`multiple` or dropped — and turns them into the same number of single requests, sent **one after
another** through the endpoint that took one file before. The endpoint's limits then apply to each
file with nothing kept in step, and the requests reach the account in the order the files are
listed. Each file is a row with its own state named in words (waiting, being handed over, handed
over, already running, failed, not sent), and a failure is written on the row that had it, with the
server's translated reason: the rest are sent regardless, and the summary afterwards counts them
("1 of 3 files could not be handed over; each says why"). A file the client can refuse without
reading it — wrong type, over the size ceiling — is listed as *not sent* with its reason rather
than vanishing into a toast, so the reader can see which of the dozen it was. Finished rows make
room for the next selection; failed ones stay and are sent again with the next press.

A page with such a form claims the window drop zone for as long as the form is shown
(`claimFileDrops` in `nzbImportRequest.ts`): the global overlay stays away, and a file dropped
anywhere on the page goes to the form instead of navigating to the LinkGrabber, which is the one
place the reader went to this page not to send it. `RemoteJobSubmitForm` is the reference.

### A Control Promises What Is Behind It

A control that reveals something — an accordion, a "show more", a tab, a link into a detail
view — is a promise that there is something there. Opening it is the reader's part of the
bargain; finding "nothing recorded yet" is the promise broken, and it costs more than the click.
It leaves the reader knowing *less* than before, because an empty panel cannot tell *never ran*
from *ran and was unremarkable*, and they now have to hold both possibilities open. The plugin
manager showed every plugin a diagnostics accordion whether or not that plugin had ever been
invoked (RD-120-28).

So: **a control that opens onto nothing is not rendered.** Not disabled, not greyed, not shown
with a zero — absent, exactly as a secondary section for a non-existent subject is absent above.
A disabled control still occupies the eye and still has to be read and dismissed.

This puts a requirement on the data, and it is the real cost of the rule: the page has to know
*in advance* whether there is anything behind the control, and it must learn that without
fetching the thing itself. Otherwise the rule quietly undoes every decision to load a panel's
content only when somebody opens it. The cheap answer is a **count carried by the list the page
already fetches** — a number, never the entries — which is how the plugin inventory came to
report `execution_count` per plugin. Where no such number exists and none can be added cheaply,
the honest move is to leave the control and say why in a comment, not to start loading
everything up front; abandoning load-on-demand is a decision that needs a measurement behind it.

The same holds for a **"More" under a long text**: a release note from an older plugin index can
run to 2000 characters, so it is clamped to three lines with a *More* link that shows it whole
and then reads *Less* — and a short note gets neither the clamp nor the link, since there is
nothing behind it (`PluginVersionPanel`, RD-1140-03).

**Where an empty view is right.** The rule is about controls, not about emptiness, and there are
three places where showing nothing is the answer rather than a failure of one:

- **A place the reader navigated to on purpose.** An empty queue, an empty link list, an empty
  account list — the reader asked "what is in here", and "nothing" is a true and useful answer
  to that question. The three states above govern it; it is not a broken promise, because no
  control claimed there was content.
- **A place that is about to have content.** A drop target, a staging area, a filter result —
  the emptiness is the current state of something the reader is actively changing, and hiding it
  would remove the very surface they need. A filter that matches nothing must say so, or the
  reader cannot tell a bad filter from an empty world.
- **A place where absence is itself the report.** "No failures in the last 24 hours", "no
  conflicts", "nothing quarantined" — here the emptiness *is* the finding, and it is worth a
  sentence of its own. The distinguishing question is whether the reader learns something by
  looking: in the diagnostics case they did not, because they could not tell "never ran" from
  "ran cleanly"; in these they do, because the scope is known and the answer is bounded.

### An Address That Leads Nowhere Yet

A link is the same kind of promise as a control: that there is a page behind it. An address that
exists only for the owner ends in a 404 or somebody else's sign-in. So an address that is not
published yet is
**written out as text, in the mono face, with a neutral "not yet published" badge beside it** —
never an anchor, never a disabled one. The reader still learns where the thing will be, and
nothing on the page can be clicked into a dead end. An address that is not even decided yet is the badge alone; a
guessed address would be a promise of its own.
Whether an address is published is the service's answer (`published` on each link of
`GET /api/v1/system/about`, one constant per address), not the page's guess, so publishing one
changes one line and every surface follows. An address
that is published is an ordinary link that opens in a new tab with `rel="noopener noreferrer"`.
`SettingsAboutTab` is the reference (RD-130-12).

### Editing a Row in Place

An area that creates entries shows the form beside the list it feeds, and pressing edit on a row
fills that form rather than opening a dialog. `FormListLayout` holds the two columns; the rules
the form obeys live in `useEditableList()`.

Nine components carried this shape before it had a name, and only the DTO and the two endpoint
paths differed between them. What the composable states once:

- **A save is an update when a row is being edited and a create otherwise**, and the saved row
  replaces the edited one in place or is appended. The list never reloads to find out what it
  already knows.
- **A save that failed keeps the form filled.** The entry the reader typed is not thrown away by
  a rejected request.
- **A delete stops the form pointing at the row.** This one is a correctness rule rather than a
  nicety: leave the form on a row the server no longer has and the next save is an update to a
  dead id, so the reader is told the request failed rather than that the thing they were editing
  is gone.
- **A delete is judged by the absence of an error, not by the presence of a response body.**
  `/api/v1/streams/channels/{id}` answers `204 No Content` while every other delete answers with
  a message, and a check for the body reports the first as a failure.

The caller keeps its own form and its own mapping from a row into it, because that is where the
DTO lives, and it keeps any message or per-row spinner of its own.

**The row being edited says so in one of three shapes**, all from `editingRowClass()` in
`utils/editingRow.ts` (RD-1120-15): a row in a box of its own turns its border primary, a row of
a hairline-divided list gets a primary bar on its left, and a row inside a card that already draws
its edges gets a primary outline. The subscriptions list keeps its own: its rows have no box, so
the edited one alone is boxed. **A form's outcome** — the refusal and the confirmation of its
last action — is `FormFeedback`: an error notice with `i-lucide-circle-alert`, a success notice
with `i-lucide-circle-check`, never one without its icon.

**A weekly time window** — from, to, the days as a checkbox group, Monday first — is
`WeekWindowRow` wherever one is edited (quiet hours, reconnect windows, the bandwidth schedule),
with the day names from `common.weekdays`.

**A duplicate is a create, and the copy opens in the form.** Somebody copies an entry because
they want one that is almost the same, so the copy is there to be changed: it is stored through
the list's ordinary create route under a free name — the original's name with `common.copy_suffix`,
counted up on a collision (`useCopyName()`) — and then fills the form exactly as pressing edit on
it would, badge and focus included (RD-150-12). One row button everywhere: `i-lucide-copy-plus`
with its label and a `title`, as the row conventions below ask of a duplicate. What the copy
takes is the entry's settings; what it leaves is what hangs on a relation — the default mark,
rules pointing at the original, counters, history — and every secret. The browser never holds a
secret, so a copy has an empty secret field and the form says it must be entered again. Where
the create route refuses the copy as it stands — a Usenet server whose username needs its
password, a hot folder on a path another one already watches — the form holds the copy as a new
entry that is not stored yet, with the field that has to change named, and the cross drops it.
Something copied to act the same way twice is stored switched off: an automation, a
subscription, a site rule. The original is never written.

### Forms Share One Shape

About sixty forms had grown up one at a time, and a reader moving between them had to look for
the save button: right-aligned in two, behind an *Active* switch in two more, "Cancel" spelled in
nine ways, seven of them not a `<form>` at all, so Enter sent nothing (RD-150-11). What most of
them already did is the standard, and a form that differs is drifting:

1. **The field that decides comes first.** A type, kind, method or mode stands directly above
   every field it governs, answered when the form opens (the interaction rule *What a choice
   governs stands after the choice*). In a form beside a list the type is the first field, before
   the name; a switch that locks a value — *unlimited* above the limit it disables — stands
   before that value, not after it.
2. **One action row, at the form's end, left-aligned.** `FormActions.vue` is the row: the primary
   action first, `type="submit"`, *Create <thing>* with `i-lucide-plus` (or its own icon) while
   creating and *Save* with `i-lucide-save` while editing; then, only while editing, *Cancel
   editing* as an **icon-only** `ghost neutral i-lucide-x` with `aria-label` and `title` — the
   cross is unambiguous and the label cost a line in a narrow column. Anything else a form offers
   (a test, a preview) follows those two. An *Active* switch is a field of the form, never a
   member of the row. Every form is a `<form>` with `@submit.prevent`, so Enter submits.
3. **Feedback above the form, required fields marked by the field.** A failure or a success is a
   `UAlert` between the section header and the `<form>`, in the form's own column — never at the
   end of the page, where the reader who pressed *Save* does not look. A field the server refuses
   empty carries `required` on its `UFormField` (Nuxt UI draws the mark) and on its control;
   optional fields carry nothing. One field per row, the hint in `description` rather than `help`,
   and the edit state follows *Editing a Row in Place*: badge, "Edit …" heading, focus.
4. **A dialog footer ends right-aligned.** The theme's `modal.slots.footer` is `justify-end`, so no
   modal names it; *Cancel* first as `color="neutral" variant="outline"` without an icon, then the
   primary action with its icon.

**A choice the service makes at saving is not drawn as a made one.** A setting whose starting value
depends on something only the service knows is a `USelect` with "decided at saving" as its first entry in
the form for a new item, and its description says by which rule; once stored it is a `USwitch`
(`SubscriptionReach`, RD-1660-04).

**Nuxt UI before anything of our own.** A control Nuxt UI offers is taken from Nuxt UI:
`UFormField` with `orientation="horizontal"` for a label-and-switch row rather than a hand-built
flex row, `USwitch label/description` where the switch stands alone, `UCheckboxGroup` for a set
of chips a person toggles (it carries the group semantics a row of buttons lacks),
`URadioGroup legend` rather than a `<p>` above it, `UAccordion` for groups that open, `UFileUpload`
for a file the person picks or drops (`accept` names the extension, not a MIME type a browser
leaves empty), `UColorPicker` in a `UPopover` for a colour with a `UInput` for the exact hex value
beside it (the picker has no keyboard operation), `UTable` for a
table of figures, and a `UButton` as the trigger of a `UCollapsible` (RD-191-02). The small parts
too (RD-1110-13): `UAvatar` with an `icon` for the tile beside a row's name, `UPageCard` with `to`
for a card that is a link, `ULink` for a link, `UBadge` for a label on a picture or a chip, a
`UButton variant="link"` for a name that opens its rename, and a `UFieldGroup` around an input
and the button that acts on it. No second UI
library, and no re-implementation of one of its components. Our own components exist only where
Nuxt UI has no counterpart and the markup would otherwise drift — `FormListLayout`,
`SectionHeader`, `FormActions`, `CopyField` — and they are compositions of Nuxt UI, not
replacements for it.

**Time, date and form validation (owner, 2026-10-06).** A time or a date is `UInputTime` /
`UInputDate`, never the browser's `<input type="time">` or `type="date"` (RD-1120-23). A date is
typed or picked: every date field is a `DateField`, the `UInputDate` with a calendar button in its
`#trailing` slot that opens a `UCalendar` in a `UPopover` — Nuxt UI's documented form. The model
is the `YYYY-MM-DD` day the settings keep, a pick closes the calendar, `min`/`max` and `disabled`
reach both halves, and week start and month names follow the interface's language. A bare
`UInputDate` outside `DateField` fails `nuxtUiFirst.test.ts` (RD-1140-09). A new form is
a `UForm` with a schema, so its validation and field errors come from Nuxt UI; an existing form is
moved to `UForm` the next time it is changed for another reason, not in a sweep of its own.

**A value to copy is a `CopyField`.** A token shown once, a header, a command, an address to
register at a provider: the value sits in a read-only `UInput` with the copy button joined to it
in a `UFieldGroup`, never as a `<code>` beside a loose button. The field keeps the value
selectable where the browser refuses the clipboard; the button says "Copied" for two seconds
after a copy that worked, a refused one raises `useCopy`'s error toast, and a caller with more to
say — where the value goes next — adds its own toast on `copied` (RD-1110-13).
`web/src/nuxtUiFirst.test.ts` holds this as a ratchet (RD-1110-01): it counts each hand-built
pattern the audit of 2026-10-05 found — framed cards, number fields, dashed empty states, tinted
notices, chevron toggles, sub-section dividers, file inputs and drop zones, trees, icon tiles,
status dots, raw links and buttons, native controls, and since RD-1120-14 button rows that
mark a selection by colour and paragraphs standing in for a `DataState`'s empty state — in every
template and fails on one more than
its `MAX`, and on one fewer until `MAX` is lowered in the same commit. A hand-built control that
stays on purpose enters the test's `ALLOWED` list only with the passage of this document that says
why, by line range and a quoted phrase; where no passage says so yet, it is written here first, or
the control is converted.

**A whole row to copy has no field.** A log entry carries an icon `UButton` at the end of its line, with the
same two seconds and the same toast. What is copied or exported to be passed on is the text the
service redacted, never what the page draws, and the page says what is missing in it
(RD-1730-08).

### Secret Fields Say What They Are For

A browser fills a password field by what the field says of itself. One that says nothing, or `off`,
which browsers do not honour on password fields, is filled with the stored rDownloader sign-in password
(RD-1640-03). So a password, a token, a key, a passphrase or a cookie is always typed into a
`SecretField`, never into a `UInput type="password"`, and its `purpose` has no default:

| `purpose` | For | What happens |
| --- | --- | --- |
| `sign-in` | the sign-in password as it is now: the sign-in, the password change, and wherever a change asks for it again (second factor, passkeys, single sign-on, restore, new access) | the password manager fills it |
| `new-sign-in` | the sign-in password being chosen, and its repetition: setup, password change | the password manager offers a new one and stores it |
| `foreign` | every other secret, a backup passphrase included: it is not the sign-in password, however personal it is | nothing fills it; a browser that stores it keeps it beside the sign-in |

`multiline` makes it a text area, for cookies and private keys. A visible user name beside a foreign secret carries no `autocomplete="username"`: the component
brings its own, a hidden `<input>` before the field, or a browser stores the secret in place of the sign-in password. The sign-in has none (RD-1650-01).

**New access is confirmed** (RD-1750-06). A form that hands out something which outlives the session — an
API token, one more area for it, a paired device — carries `NewAccessConfirmation` as its last field: the
password, and for somebody who signed in with a passkey or through the provider a button to sign in once
more. It shows nothing while the sign-in is switched off for this computer. Switching it off asks the same,
under the switch and only until it is saved.

**A stored secret belongs to its address** (RD-1650-08). While an edit names the address the secret
was entered for, the empty field says that it is kept. As soon as another host, port, scheme, provider
or kind is typed, the field is marked required and its description is
`common.forms.credential_address_changed`, before anything is sent; where the target may do without one
and the form has no switch for removing it, `common.forms.credential_leave_out` stands under the field.
`utils/credentialAddress.ts` compares addresses for every form, as the server does.

**The archive password is not a secret field.** It is public in nature and shown with its package, so
it is a plain `UInput` in a monospaced font wherever it is typed, in *Add links* as in *Edit package*:
what is in it can be seen. `web/src/secretFields.test.ts` refuses a password field beside the component,
a field with a secret's name without it, a missing purpose, and a sign-in purpose outside the list of
places that ask for the sign-in password. A page outside the interface with a token field (the
extension's options, the capture agent's link page) writes the same attributes by hand and is held to them.

### Section Headers

Every section of this interface opens the same way: a small monospaced eyebrow, a heading, and —
when the heading does not say enough on its own — one sentence under it. Until 1.0.9 that block
was written out by hand, 73 times across 49 files, and with nothing owning it, it drifted. The
heading had four spellings, and two of them had lost `font-semibold` while the other fifty-seven
kept it. The description had twelve, mixing `mt-1` with `mt-2`, `text-sm leading-6` with `text-xs
leading-5`, and `max-w-3xl` with `max-w-prose` with no rule behind any of it. This is the same
failure recorded above for the subscriptions list: a visual decision with no home does not stay
decided.

`SectionHeader.vue` owns it now, and offers three levels, which are a hierarchy rather than a
size picker:

- **`page`** — the header of a settings page or a view. An `h2` at `text-xl`, description at
  `text-sm` over `max-w-3xl`. Every settings page has exactly one, with a description, and
  `SettingsHeaders.test.ts` mounts each page to count it (RD-110-29).
- **`card`** — a framed card inside such a tab, and the default. An `h3` at `text-lg`, description
  at `text-sm` over `max-w-prose`.
- **`sub`** — a section inside a card. An `h3` at `text-base`, description at `text-xs` over
  `max-w-prose`.

The description width is fixed per level on purpose: line length is a readability rule, not a
per-site choice. A description that carries markup — a monospaced scope name, a link — goes in the
`description` slot instead of the prop.

Anything a section needs beside its heading — a switch, a badge, a count, a button — stays in the
caller's own flex row. The component is the text block, not the bar it may sit in.

Three shapes deliberately keep their own markup, because they are not section headers: the `h1`
splash heading of the login and wizard screens, the stat tile (eyebrow, a numeric figure, a hint)
— one component, `StatTiles`, for the statistics, the clean-up and the system facts
(RD-1120-15); the cards below the download list are `QueueOverviewCards`, where info is waiting,
primary active, success done, neutral paused, and warning is kept for what needs attention
(RD-1770-01) — and the eyebrow used as a bare label for a value, as the regular-expression editor
does for the pattern it generates.

### Row and List Conventions

A list row is the most repeated piece of interface in this application, and until 1.0.1 each view
had invented its own version. These conventions are not new rules — they are what most of the code
already did, written down so the next view does not have to guess, and so a drifting one can be
recognised as drifting.

- **Row actions** are `size="xs" variant="ghost"`. Edit and delete are icon-only —
  `i-lucide-pencil` in neutral, `i-lucide-trash-2` in `color="error"` — and each carries both an
  `aria-label` and a `title`, since an icon alone names nothing. See `docs/accessibility.md`.
- **An action that is not self-evident gets a label beside its icon**: test, connect, enqueue,
  duplicate. Edit and delete do not need one; a test button does. The selection bar and the
  package rows of the two queue lists are the exception below.
- **A row whose items offer different actions keeps the shared ones in fixed columns**
  (RD-1260-05). The account row's first line is a grid — switch, name, a slot per status icon
  (key, cookie), then *Test*, *Edit*, *Delete* — so every account has them in the same place,
  whatever else it offers; it never wraps. What only some items have (*Connect*, *Take over from
  browser*, the test and traffic badges) goes to a second line under the name, drawn only when
  there is something on it. The row measures itself (`@container`): below `@sm` *Test* keeps
  its icon, with the name as `aria-label` and `title`, and the name is cut, not the actions.
  A category row does the same with *Duplicate*, and its status badges (*Default*, *Hidden*)
  wrap under the name instead of pushing the actions out (RD-1430-03). A row in a `grid` list
  carries `min-w-0`: without it the track grows to the row's content — the grouped category
  list was 531 px wide in a 358 px card.
- **The two queue lists are built in one order** (RD-1230-02, owner 2026-10-09). The row right
  above the list (`QueueListBar`) starts with *Select all* — its label what is selected, packages
  and files apart (see *A selection is counted in packages and files* below) — and open/close all; then the list's
  own search or filters; then, at the end, *Export all*, *Show metadata* and the figures. It
  stands at the list, after the notices, so the count is read where the ticks are. The selection
  bar (`BulkActionBar`) follows it: the badge reads the same count in both lists, then category,
  priority and post-processing, then the actions both lists offer in one order — start (the
  LinkGrabber's enqueue), pause (its enqueue paused), show in list, export — then the list's own
  (stop, extract, rename, re-resolve; to a new package, hand over), its red ones with a count, and
  remove last, as a row's delete stands next to its menu. The orders are
  `web/src/utils/listLayout.ts`, and `views/listLayout.test.ts` reads both views against them.
  Filters only one list has may wait behind a button (the LinkGrabber's *Filters*, counting what is
  set behind it) so the row stays one line. A package row in either list has its category first
  among its controls, then the priority, then start (enqueue) as an icon, and its ⋯ menu last.
- **A selection bar fits one line, and its X never leaves the window** (RD-1220-03, RD-1230-02).
  Every action is an icon with `aria-label` and `title` — extract, show in list and re-resolve
  too. This replaces the label rule above for the selection bar (owner, 2026-10-09): the bar
  repeats the icons of the rows it acts on, its order is learned once for both lists, and a second
  line cost more than the words gave; the tooltip and the accessible name still say what each
  does. A red action with a count shows its icon and the number (*↺ 3*), the sentence (*Reset 3
  files*, *Delete 1 package*) as its name, and the tooltip adds what the number counts (*Reset 3
  files: 3 files of the selection that are not running*, *…: 1 package whose files are all
  selected*, RD-1260-07); every figure on a button says in its tooltip what it counts.
  From a 1440 px window the bar is one line; the actions wrap inside a group that may shrink, the
  X stands outside it, last in the tab order, and does not shrink.
  Its pulldowns show what was chosen for this selection: a choice applies at once, so
  they are empty again as soon as a row is ticked or unticked (`useSelectionChoice`, RD-1650-14). An
  action that takes more than what is ticked says so in its tooltip, as the LinkGrabber's export does
  for a package with links that are not ticked.
- **An action with a start-mode variant offers the variant as a second button, never as a
  hidden modifier.** "Add" and "Add paused" are the pair the LinkGrabber toolbar established;
  a row and a selection bar offering the same action repeat that pair verbatim — same icons
  (`i-lucide-arrow-down-to-line` and `i-lucide-pause`), same names (as icons since RD-1230-02, as
  a Downloads package row's start is), the variant in
  `color="neutral" variant="outline"` beside the primary one, and a `title` saying what the
  variant does differently. Both are enabled by exactly the same condition: a control that is
  dead for one kind of row in the list it acts on reads as a broken feature, and that is how
  "add paused" stayed disabled for a LinkGrabber holding only NZBs (RD-107-09).
- **Expanding a row** uses the chevron pair `i-lucide-chevron-right` / `i-lucide-chevron-down`
  with `aria-expanded`, so the control looks like what it does. A row that opens something must
  not be a text button, and a text button must not open a row.
- **Destructive actions go through `useConfirm()`** with `destructive: true` and
  `confirmIcon: 'i-lucide-trash-2'`. This is the Interaction Rule above, stated concretely: the
  rule existed, and the subscriptions list still deleted without asking.
- **A destructive action that reaches past this machine says where it reaches, and is never the
  same button as the local one.** A remote job can end two ways — deleted in the person's account
  at the provider, or cleared out of the list here — and one "delete" doing both is how somebody
  loses a torrent they meant to keep. So they are two buttons: the local one is the ordinary
  icon-only `i-lucide-trash-2` in `color="error"`, and the remote one carries a label beside its
  own icon under the rule two bullets up, because it is not self-evident. Both confirm, and the
  two dialogs are written to be told apart: the remote one names the account it reaches, says the
  change happens outside this machine and cannot be undone, and says what stays behind
  afterwards; the local one says in one line that whatever the provider holds is untouched. The
  confirmation is also a value the request carries, not only a dialog — the server refuses an
  unconfirmed one — so a client that never drew the dialog still deletes nothing.
  `SettingsRemoteJobsCard.vue` is the implementation (RD-108-04). For the whole list the pair is
  one *Clear list* menu over what the provider and state filters show — the local entry neutral,
  the provider one red and in a group of its own, each question naming the count, the providers
  and the jobs left running — in `RemoteJobsClearMenu.vue` (RD-1200-01).
- **What the interface calls a proposal carries the way out of itself, and only a proposal
  does.** A mirror group built on a shared file name alone already reads differently from one a
  page declared — `5 possible mirrors` rather than `5 mirrors`, a warning colour, a dashed edge,
  the evidence in the title — and a reading that cannot be acted on is a label, not a statement.
  So the proposal's row offers *Ungroup these links* and the other two do not offer it at all:
  absent rather than disabled, because a dead control reads as a broken feature, and because a
  contradiction against a declaration or a matching size is a finding about the *source* rather
  than something one package may click away. The server refuses those two as well, so a client
  that offers the action wrongly still changes nothing (RD-110-34).
- **A confirmation that empties a store says how many records go, and says it before it asks.**
  "41,208 log records will be removed for good" is a question somebody reads; "clear the logs?"
  is one they answer out of habit, and the difference is the whole value of the dialog. So the
  count is fetched before the button is drawn (`GET /api/v1/system/data-reset`), it stands in the
  question rather than only in the answer, and the question also names what *stays* — the other
  stores, the queue, the settings — because a clear button's real cost is the fear that it
  took more than it said. The button is dead while the store is already empty, under the rule
  above about controls that cannot do anything. The answer then reports the number that actually
  went, which is not always the number in the question. Like the remote-job rule above, the
  confirmation is also a value the request carries (`confirmed: true`) and the server refuses an
  unconfirmed one, which is what lets the same action be offered to an agent over MCP.
  `SettingsDataResetButton.vue` is the implementation (RD-120-34). The same button sits at the
  notification history (RD-130-08), where what stays includes the deliveries still queued or
  retrying — a list that is not empty afterwards must not read as a clear that failed. Cancelling
  those is a second button beside it with its own words ("Discard pending", RD-170-11), never an
  option of the clear: its question says the notifications will not be sent. It is absent rather
  than dead while nothing is pending, because in the usual state there is never anything to
  discard and a permanently disabled second button is noise.
- **A menu holds at most one red entry, and it stands apart.** Red marks the entry that throws
  away something nobody gets back by waiting; entries that only tidy up what has already stopped
  are neutral, however much they take. In *Clear list* on Downloads that is *Clear the entire
  list*, the one entry that also stops running work, in a group of its own so a slip from its
  neighbour lands on the separator; *Remove all stopped packages* beside it is not red. Its
  question follows the rule above — how many packages go, how many are still active, what stays
  (finished files) — and carries the second decision, partial files, as an unticked box; the
  request says it was confirmed and the server refuses it otherwise. `clearItems` in
  `DownloadsView.vue` and `ClearEverythingModal.vue` are the implementation (RD-180-21).
  Deleting packages asks the same way: the question says finished files stay, and taking them
  from disk too is an unticked box with the hint of what stays (extracted contents), decided per
  deletion and never a setting (`PackageDeleteModal.vue`, RD-1530-02).
- **"Reset failed" is a menu beside *Clear list*, neutral, with the number in every entry**
  (RD-1190-15). Failed, blocked, both — over the list as the filter shows it; an entry with no
  file is dead and the button too when there is neither. A cancelled file is not offered: it was
  stopped on purpose. The confirmation is the reset's own (`ResetConfirmModal.vue`, the files
  named), and the request names the files by state — `filter` on the bulk endpoint — wherever
  that is exactly what the list shows; under a name search it sends the ids. A package's menu
  offers the same for that package while it holds such a file. `QueueResetFailedMenu.vue` and
  `useResetFailed.ts` are the implementation.
- **An action that deletes nothing but cannot be undone asks once, without the destructive
  styling.** `useConfirm()` with the action's own icon and no `destructive: true` — the red
  button and the bin say "this is gone", and saying that about a grouping that leaves every link
  in the list is a lie that teaches people to click past the real one. The question names what
  stays (the links) and what goes (the grouping), and says the decision holds afterwards.
- **A settings list of cards pins each card's actions to its footer.** Where the entries of a
  settings list are cards side by side — the installed plugins are the reference,
  `PluginCard.vue` (RD-180-22) — each is a `UCard`: who the entry is in `#header` (icon, name,
  badges in one row, one muted meta line), what it holds as labelled rows in the body (a small
  uppercase label in a fixed left column, the values beside it), and the actions on the whole
  entry in `#footer`, the destructive one left in `color="error"`, the others right with the
  most used last. The root is a flex column and the body takes the free height, so cards in a
  grid row are equally tall and every footer sits at the same place: buttons that move with the
  content above them are hunted for, not found. A per-row action inside the body (a superseded
  version) stays an icon-only row action under the rules above.
- **A switch is the control for a boolean that takes effect immediately** — enabling an account,
  a subscription, a plugin step. A coloured dot is a status, not a control; if the value can be
  changed, it is a switch.
- **Inside a dialog, a switch may instead arm something the Save then does** — "remove the stored
  password", "rename the folder too". Two rules keep that from reading as a setting: it is
  disabled while it would do nothing (the folder switch is dead until the name actually changes),
  and when it is on, the dialog states in one line what Save will do beyond writing a field. A
  switch that moves data and says nothing is how somebody finds their files somewhere else.
- **State is named, not implied by colour alone.** A badge carries text; colour reinforces it.
- **A status dot is a `UChip standalone`, and only ever the colour beside a word.** The row names
  the state — a "Disabled" badge, the switch, "Expired" under a token — and the dot repeats it:
  green for on, red for expired, none for off. A dot that would be the only carrier of a state is
  a `UBadge` with the word instead (RD-1110-13).
- **A state nothing can be done from says why, and is the only kind that reads as an error.**
  Every other unhappy candidate state means *nothing good is known yet* — the hoster reports the
  file as gone, no account could check it, the check itself failed — and all of them stay
  selectable, because the person may still be right. `unresolvable` is the one exception: the
  address was reached and answered with a page rather than a file, so starting it could only
  store somebody's error page under a file's name. It is the one candidate state that is not
  queueable, it wears the same colour as a confirmed failure rather than the amber of a caveat,
  and its badge carries the reason in its title — a greyed-out checkbox with no sentence beside
  it is a dead end the reader has to guess at (RD-110-07).
- **A state that is a relation names the other end of it.** `duplicate` said only `duplicate` for
  a year: two links of two different hosters carrying it read as a collision in the dedup key,
  and nothing on screen said the address had simply been added before. A badge whose word only
  makes sense against something else — a duplicate *of* what, blocked *by* what — spells that out
  in the label where it fits and in its title where it does not (RD-109-43).
- **What the application did not resolve itself is shown as a chip that names its source.** A
  field a plugin contributed — an enricher's rating, a look-up from a service outside this
  machine — sits in its own wrapping row below the row it belongs to, as a monospaced badge
  reading `<label>: <value>`, with a tooltip naming the full field, the plugin and the time it
  answered. The label is the field name's last segment, translated where the catalogue knows it
  (`common.enrichment.fields`) and printed as it is where it does not. Never merged into the
  row's own text: a value somebody else supplied has to stay recognisable as somebody else's
  answer, and a stale one as stale. The LinkGrabber candidate row and the download-list package
  header use the one `EnrichmentChips` component for exactly this, and each of the two views
  carries a "Show metadata" `USwitch` at the right end of its toolbar that hides the row in this
  browser without touching the stored fields (RD-150-19).
- **A list that shows part of itself says which part, and how much it is holding back.** Where
  the default is not "everything" — the subscription archive keeps the hits a filter rejected,
  because an unwritten one would be rediscovered on every poll, and defaults to the accepted
  ones — the control that changes it sits above the list and the number of hidden rows is
  stated beside it. A default that quietly narrows a list is how a working filter gets reported
  as broken. The same applies to a boundary the list cannot show past: a fetch that returned a
  full page says so, rather than letting "nothing matched" stand for "nothing was asked for".
- **A stored error is a sentence in the reader's language, with the raw text visible under it.** A
  poll or a recording stores a stable code or the English words of the tool that failed.
  `PollErrorText.vue` shows the code's translation, and for anything else a general sentence and
  the raw text as its detail, on screen and not in a tooltip (`utils/pollError.ts`, RD-1650-24).
- **A log row is read left to right in the order a person triages: when, how bad, where, what
  code, which job, what happened.** Time in tabular figures, the level as a named badge whose
  colour only reinforces the word, component and correlation id in the monospaced face, the
  stable code as an outlined chip, and the message last because it is the one cell that wraps.
  Anything the event carried beyond that — the other fields — sits behind the chevron pair with
  `aria-expanded`, never inline: a row that showed six key-value pairs beside its message would
  be six lines tall for the one record in fifty that anyone opens. The filter bar stands above
  the list, the retention in force is stated beside the heading, and a full page says so under
  the list with the control that fetches the page behind it (`LogsView.vue`, RD-110-02).
- **A count beside a heading counts the things the list is about, not the rows it happens to
  draw.** The plugin view counted installed version directories and reported 44 for a package of
  43 plugins, because an upgrade leaves the version it replaced in place and that leftover stood
  as a row of its own (RD-108-10). Where one thing can be present more than once, the extra
  copies belong under the thing they are copies of — a collapsed sub-entry inside its row, with
  the chevron pair and `aria-expanded` like any other expansion — and the count stays a count of
  things. The number is read against something outside the screen: how many plugins were
  installed, how many accounts exist. A count that answers a different question than the one it
  looks like it answers is a bug report waiting to be written.
- **A filter with more groups than a line holds is a wrapping chip row, not a tab bar.** A tab
  bar divides one line among its entries, so every entry added shortens every label — and the
  plugin manager's type bar reached twelve entries with the eleventh plugin world, `remote-job`,
  at which point ten of them read "Benachrich… 3" and "Ordner-Cr… 6" and nobody could tell what
  the groups were (RD-107-17). That is growth, not a defect, so the answer is not a wider row but
  a shape that grows with the number: a `URadioGroup variant="card" indicator="hidden"
  orientation="horizontal" size="xs"`, whose card fieldset wraps, one card per group carrying the
  full name and the group's count in a badge beside it (the `#label` slot), the chosen one tinted
  in `primary`. A settings page already scrolls, so height is free where
  width is not, and the row behaves the same at 400 px as at 1600 px — only the number of lines
  changes. The two obvious alternatives were weighed and rejected for stated reasons: **a select
  shows one count at a time**, and the counts are the whole reason the control is worth having —
  they answer "how many resolvers are installed" before the choice is made, not after it; **a
  side list costs a column** at exactly the widths where the cards it filters need two, and the
  split beside a list is already spoken for by the form rule below. The group has an
  `aria-label` and every card is a radio Reka checks, because a selection stated only by fill
  colour is the "state is named, not implied by colour alone" rule broken again. A tab bar
  remains right for a handful of stable sections — Routing's four, the wizard's steps; the chip
  row is for a set whose size follows what is installed. Reference implementation:
  `SettingsPluginsTab.vue`.
- **One value out of a handful is the same radio row, everywhere.** The torrent detail views,
  the media presets, the SponsorBlock and subtitle modes, the statistics ranges and the two
  category filters were seven rows of buttons in three looks, four of them telling the chosen
  value by colour alone (RD-1120-14). All seven are now the chip row above — a `URadioGroup`
  with the theme's compact card (`radioGroup` in `web/src/uiTheme.ts`) and an `aria-label` — so
  a screen reader hears "radio, checked" and every row looks alike. A value that cannot be
  chosen right now is a `disabled` item that keeps its place, its reason in a `title` on the
  label. The guard test counts a `UButton` whose `:variant` follows a comparison of two values
  as `toggle-group`; a button coloured for one fixed case is not one.
- **A persistent review archive pages and filters at its source.** The subscription archive may
  outlive the process and grow past what a browser should receive at once. It starts on the set
  requiring a decision, shows totals for every state, and asks the server for 50 stable rows at a
  time. A bulk decision names the total and acts on one server-side snapshot across every page;
  it is never implemented by looping only over the rows currently rendered.
  A decided hit is queued again from its row or by ticking rows (RD-1150-04): those checkboxes
  are a selection, not a bulk decision — they name the hits by id, the page checkbox ticks the
  rows of the page on screen, and a hit with nothing to fetch has no checkbox and its action is
  off with the reason in its `title`.
- **A list of typed steps is rows of named fields, and where the order is meaning it can be
  changed.** An automation's actions established the row: a kind select on the left, the fields
  that kind needs beside it, one `i-lucide-x` in `color="error"` to remove it, and a
  `size="xs" variant="soft"` add button under the list. A site rule's steps take the same row
  and add the one thing actions do not need — the steps run in sequence and read each other's
  variables, so the row also carries `i-lucide-chevron-up` and `i-lucide-chevron-down`, each
  with an `aria-label` and a `title`, disabled at the ends rather than absent there. The
  position is printed in front of the kind in monospace, because "step 3" is how the refusal
  that follows will name it. Changing the kind clears the fields the old kind owned instead of
  carrying them over into a shape they do not fit; what survives is the variable the step
  writes into, which is the one field every kind has. There is **no free-text JSON box** as the
  only way in — that is where people stop (RD-110-08). A second list of the same steps — the
  steps a site rule runs once per entry (RD-1170-02) — is the same rows again, behind a `USwitch`
  under its own section header; switching it off keeps what was typed, and a field it excludes
  (the page-wide mirrors box) is disabled while it is on rather than hidden.
- **Something with a shape a person is guessing at gets a trial run before it is saved.** A site
  rule, a regular expression, a connection: the control is a labelled `i-lucide-flask-conical`
  button under the form, enabled only once the form carries what the service would need, and its
  result appears beneath it rather than as a toast — a toast is gone before the third link has
  been read. The result states what was produced *and* what the application will make of it:
  the links, the name that was read, the cost in requests, and per row the same verdict the real
  path applies, named in text with colour behind it. It never saves anything as a side effect,
  and it says which address it actually reached, which is not always the one that was typed.
- **An image in a row is decoration, and behaves like it.** A thumbnail is `size-12`, square,
  `object-cover`, with `bg-elevated` standing in until it loads and `loading="lazy"` so a long
  list does not fetch what nobody scrolled to. Its `alt` is empty: the row's text already names
  the thing, and a screen reader repeating the title as an image label is noise. An `@error`
  handler hides it, because a dead address must leave a gap rather than a broken-image glyph.
- **An overlay that only one row may have does not fade out.** Where neighbouring rows each
  carry their own overlay and the open one is decided globally, the leaving row's content is
  still on screen while the arriving row's is drawn — and two enlarged pictures a thumbnail's
  height apart read as one picture that failed to change. The closed state gets no animation,
  so the content goes in the same tick the row loses the slot. The picture inside carries a
  key on its address as well: an `img` keeps the pixels it has until a new address decodes.
- **A row without its picture keeps the picture's place.** A list where some rows carry a
  cover and others do not starts its titles in two different columns, and that is what makes a
  long list read as restless. Where a thumbnail can appear, its absence is filled by a
  placeholder of the same `size-12` on `bg-elevated`, carrying the application's own mark
  (`favicon.svg`) as a background, `aria-hidden` and without an `alt`: it is decoration
  standing in for decoration, and it must never look like a picture of the thing itself. It is
  one component, `CoverPlaceholder.vue`, wherever covers are drawn — the subscription hits and
  the indexer search's detailed rows — and stands in as well for a cover the person's setting
  does not load or whose address failed.
- **A picture the row is a decision about is enlarged in the row, not in the detail below.**
  This reverses what this document said until 1.0.6 — *"a larger version belongs in the
  expanded detail, never in the row"* — and the reversal is deliberate rather than a drift.
  The old rule was written for decoration and still holds for decoration. A cover on an
  indexer hit is not decoration: it is the fastest answer to "is this the film I meant", and
  at `size-12` it answers nothing — so the picture stood twice, uselessly small where the
  choice is made and usefully large behind a chevron nobody opens to look at a picture. The
  large copy now hangs off the thumbnail itself in a portalled popover, so it neither moves the
  list nor gets clipped by an accordion. It opens without a deliberate delay, is bounded to about
  512 px wide and to the window's actual free height, and uses collision padding to remain
  visible. A bounded, visible server page may preload these thumbnails; a virtual list still
  loads distant decoration lazily. The copy in the detail is gone.
  **The popover stays anchored to its row; the height it may use is read from the popover, not
  guessed from the viewport.** A cover that overran two thirds of the window height regardless of
  how tall the window actually was was reported as leaving a third of it unused. The fix is not a
  larger fixed percentage - a static number is always either too cautious on a tall window or, for
  a row near the bottom, too generous for what the row's own position leaves free. Reka's popper
  already answers that question itself: `align: 'start'` extends the popover downward from a row
  near the top, but flips to `align: 'end'` and extends upward instead for a row near the bottom
  (`side` flips the same way if there is no room to the trigger's preferred side), and once that
  placement is settled it publishes the space actually left over as the
  `--reka-popover-content-available-height`/`-width` custom properties. The image's `max-height`
  is bound to that value (minus what the content wrapper's own `p-1` padding and border take back
  out of it), so it fills whatever the row's true position leaves, at both ends of the list,
  without the popover ever needing to detach from the row and re-center in the window. Detaching
  would have gained a little more image for the cost of the one thing this pattern exists for -
  the visible line back to the row the picture is answering "is this the one" for - and the
  dynamic bound reaches the same "as tall as the window allows" outcome without paying it. The
  width stays independently capped at `min(32rem, 100vw - 2rem)`, because a landscape cover has no
  reason to grow just because the popover's placement happens to leave more room to one side.
  **Hover is the pointer's way in and never the only one.** The trigger is a `<button>` with
  a name and `aria-expanded`; the pointer opens it, keyboard focus opens it, a tap opens and
  pins it, `Escape` closes it, and focus never leaves the button, so there is none to hand
  back. A touchscreen has no hover at all, and an enlargement hung on `:hover` alone would
  simply not exist for the people using one (`docs/accessibility.md`, WCAG 2.1.1 and 1.4.13).
  **Exactly one enlarged cover stands open, anywhere on screen.** Rows are drawn in two
  places and a windowed list creates and destroys them while scrolling, so no row and no
  ancestor can decide this: one owner outside the component tree holds which row is open, and
  a row that opens takes that slot from whoever had it. A row only ever gives the slot up
  while it still holds it, which is what makes the `mouseleave` that arrives after the next
  row's `mouseenter` harmless instead of a flicker.
  **A pin outlasts a pointer passing by; it is covered, not discarded.** Pinning is a stated
  decision and crossing the list with a pointer is not, but only one cover may show — so the
  two are kept apart rather than ranked. A pointer or keyboard focus borrows the single slot
  for exactly as long as it lasts, and when it ends the pinned cover is shown again. Only
  another deliberate act takes a pin away: pinning a different row, a second tap on the
  pinned one, `Escape`, or a click outside. The alternative — letting a pass-by clear the pin
  — is simpler to build and loses the person's decision to an accident of where the pointer
  travelled; freezing hover for as long as something is pinned keeps the decision but reads
  as a list that stopped responding.
  **The switch for third-party pictures governs the large one too:** with image loading off
  there is no thumbnail, so there is nothing to enlarge and nothing fetched.
- **A review list that grows on its own belongs in a drawer, not in the page.** The
  LinkGrabber's indexer hits are a second list sitting above the one the screen is named after.
  As a panel in the page it unfolded itself when there were hits and grew with every hit that
  arrived afterwards, so the rows underneath moved while somebody was reading them. It is now a
  one-line header — title, the count as a badge, the hint — with a button that opens a drawer in
  scale-background mode; the groups live in the drawer. Four rules come with that:
  - **Nothing opens itself.** Not on load, not when a poll finds something. The badge is what
    says there is work; opening it is the reader's decision. This reverses RD-106-18, which had
    the panel unfold on hits — right for a small box, wrong for something worth reading.
  - **Asking for a check opens it.** "Check all" is a question about what the indexers will
    find, and the answer is in the drawer, so that one button opens it and loads it. A page that
    merely loaded is not asking anything.
  - **The scale-background effect needs its wrapper.** `should-scale-background` only works if
    an ancestor carries `data-vaul-drawer-wrapper`; in this application that is the element
    around the whole control-room layout in `App.vue`. A drawer added elsewhere inherits it.
  - **A list under the reader's hand does not move (RD-1250-13).** While the drawer is open, an
    *open* group's hits that arrive are read but held behind a small "+N new" button in that
    group's header — no banner that grows the drawer; a row shown keeps its place, a page turned
    is read up to the group's watermark, and "+N new" or closing the drawer brings the rest in.
    A folded group follows the counts at once, and a group whose first hit arrives joins folded
    at the bottom (owner, 2026-10-21). "All" in a bulk action is every page of the list as it was
    last drawn — up to its watermark — never "whatever is pending by now"; for a folded group
    that is what its badge counts. Once a bulk action has decided an open group's rows, nothing
    under the hand is left to hold: the group is drawn as it is, held hits included
    (owner, 2026-10-22).

  Inside the drawer the older rules still hold: individual subscriptions start closed and fetch
  their first page on demand, the person's manual open/closed state wins over any event, and a
  zero total carries neither an undecided-work label nor a decorative zero badge.
- **Choose before fetching: a page of many releases is picked from, then resolved
  (RD-1170-03).** A series page lists thirty releases and each costs a captcha, so the LinkGrabber
  does not fetch them on the paste; the page waits in the same one-line header and drawer as the
  indexer hits (above), with the count of releases still open. The paste asked for the choice, so
  that paste opens the drawer — nothing else does. Inside, one block per page:
  - **Grouped by season, picked by season.** A row per release under a header row per season;
    the header's checkbox takes every release of the season the filters show, and is partly
    checked while only some are. A season pack is a release without an episode, labelled so.
  - **Quick filters over the page's own values.** Season, episode (with "season pack"),
    resolution and language as selects, each offered only where the page has more than one value,
    each narrowing what is shown and what "pick all shown" takes.
  - **One action, named by what it does.** *Fetch links* carries the count it will fetch and is
    disabled at zero; it resolves only what is ticked, one release after the other. A release
    that is done or underway cannot be ticked; one whose captcha went unanswered or that failed
    can, and its badge says why in words.
  - **Every intake asks, not only the paste field (RD-1190-17).** A page copied to the clipboard,
    sent by the browser extension or by Click'n'Load asked for the choice as much as a paste
    did: on the LinkGrabber the drawer opens, on any other view a toast with *Choose* leads there
    and the drawer opens on arrival. *Take all* fetches every release still open — for a page
    without captchas the choice is a convenience, not a cost.
  - **A list that vanished is not an error.** *Fetch* lists the page again (the first stage
    asks no captcha) and fetches the same releases; *Stop* and *Discard* let it go silently. The
    drawer is not part of the header that disappears with the last list: it closes instead.
  - **The round is visible and stoppable.** The block's header counts the round ("3 of 8"), says
    *Waiting for captcha* while a person is needed, and offers *Stop*; discarding the list is the
    trash button beside it. Each finished release becomes one package in the list underneath.
- **A subscription's hits may be cards instead of rows, and the subscription decides
  (RD-120-37).** The review drawer draws each group the way its own subscription asks — `list`,
  the default and what every subscription showed before the choice existed, or `cards`, a slider.
  Checked against the rules above before it was built, and it keeps them rather than adding
  exceptions:
  - **Same facts, one reading.** Card, row and details take every value from
    `web/src/utils/subscriptionHit.ts`; a second derivation for the card would drift from the row
    the way the two hit rows once did (RD-101-17). What the indexer did not send is absent from
    the card, never a placeholder. The name is `tvtitle`/`imdbtitle`, artist and album, or the
    head of the release name up to its episode, season, year or resolution token; the release
    group is `team` or the scene suffix `-GROUP`, and a title with spaces has none.
  - **Same actions, same confirmations.** Queue and dismiss are one component
    (`SubscriptionItemActions.vue`) in both views, and the header with *Queue all* / *Dismiss all*
    and their confirmations is the group's, not the view's — one component
    (`IndexerReviewBulkActions.vue`) in the header and again in the footer under every open group
    with hits, whether or not it has pages (RD-1101-01). The card's *Details* opens **one**
    panel under the slider with the same `SubscriptionItemDetails` the row expands.
  - **One height.** Each band — release name, subtitle, chips, actions — keeps its size with or
    without content (the text part is a fixed `12rem`), so a card without cover, size or group
    does not make the slider jump.
  - **The release name is the heading, and nothing on the card says a thing twice (RD-130-13).**
    A short name used to stand above it — "The Big Bang Theory" over
    `The.Big.Bang.Theory.2007.S11E23…` — repeating the release name's own head and making every
    card a line taller. The name still labels the card for a screen reader and gives the tile its
    initials; on the card, the release name is it.
  - **The slider is the paging; it holds every hit (RD-130-13).** A pagination bar under a
    carousel is two ways of paging stacked on each other, so a card group has none — the list
    keeps its bar. The slider counts all the subscription's hits, reads them fifty at a time
    while the page shown or the next one reaches past what it has, and holds a pulsing place for
    a card still on its way. Only the current page is rendered, so a long archive costs a longer
    array, not more cards — which is also why it is no `UCarousel`, whose Embla track keeps every
    slide in the DOM. Past ten pages the dots give way to a "Page 3 of 40" counter. Cards are
    at least 15 rem wide: a narrow window shows fewer per page, never thinner ones.
  - **The slider ends where the hits end (RD-1101-01).** It never wraps, in either direction and
    by no input — arrows, arrow keys, swipe or autoplay: a slider that went on from the first hit
    after the last hid that the list was over. Previous is disabled on the first page, next on
    the last page of the subscription's whole total, not of the hits read so far, so the end is
    the true end; a hit that arrives later adds a page and enables next again.
  - **The picture has the subscription's ratio, not a height (RD-120-42).** Five ratios, chosen
    per subscription in the form beside *View* and *Autoplay* and offered only for cards: **1:1**
    (square covers), **3:2**, **16:9**, **4:3** and **2:1**, the default — the closest to the
    fixed picture height every card had before the choice existed, so an existing subscription
    looks as it did. The picture area is CSS `aspect-ratio` over the card's full width; the cover
    is positioned out of the flow with `object-cover`, so it fills and crops the area and a large
    picture can never stretch it, and the initials tile or symbol fills the same area. All cards
    of one slider share one width and one ratio, so they keep one height; a narrow window keeps
    the ratio and shows fewer cards rather than squashing them. The five spellings are the ratios
    themselves, identical in every language; only 2:1 carries a translated "(default)".
  - **A picture that is not there is a tile, not a gap.** Without a cover — or with third-party
    pictures switched off, which governs cards exactly as it governs rows — the picture band is a
    colour with up to three initials (`The Big Bang Theory` → `BBT`, a leading article skipped),
    or a symbol by category (a note for Newznab 3xxx, an arrow otherwise) when the name has no
    letter to take. The colour is FNV-1a over the name into a fixed palette of eight colours dark
    enough for white initials, so the same series is always the same colour.
  - **Operable without a pointer.** The track is focusable and turns pages with the arrow keys,
    with a visible focus ring; the arrows and the page dots are buttons with names ("Page 2 of 3"),
    the current dot carries `aria-current`; a horizontal swipe of 50 px turns a page (`touch-action:
    pan-y` keeps vertical scrolling). The slider is a labelled region with
    `aria-roledescription` "carousel", each card a "card".
  - **Autoplay never takes the page away (WCAG 2.2.2).** A second per-subscription option, off by
    default and offered in the form only for cards. One fixed interval of **6 seconds**
    (`CARD_AUTOPLAY_MS`), no setting for it. It stops on the last page. It has a
    visible pause/resume control, and it holds while the pointer is over the slider, while
    anything in it except that control has focus, while the details panel is open and while the
    tab is hidden; a page turned by hand restarts the interval. Under `prefers-reduced-motion:
    reduce` it does not run and the control is not shown. While it runs the track is
    `aria-live="off"`, otherwise `polite`.
- **An action whose result arrives later says so twice.** A row action the server accepts
  before it has run — "check now" on a subscription — marks its own control busy for the
  length of the request, and says in the view's notice line that it was started, in words that
  do not claim it finished. The end arrives through the event stream and replaces that line
  with what actually happened. The busy state is per row, never global: checking one
  subscription must not lock its neighbours' buttons. And it ends with the request rather than
  with the work, because a control that waits for an event which may never arrive is a control
  that never comes back — the notice, not the button, carries the rest of the story.
- **A long list windows itself, and says how long it is.** Past sixty rows the queue and the
  LinkGrabber render only what is near the viewport, through one shared block
  (`VirtualRowList.vue`). Three rules come with it, and they are the pattern rather than the
  optimisation:
  - **A tree is flattened before it is windowed.** Both lists are packages with children, and a
    window can only slide over a flat sequence. The view builds one stream of rows with stable
    keys — the package header, then its children while it is open — and collapsing is a filter
    on that stream, not a `v-if` inside a package. The key survives a reorder, which is what
    lets the focus and the selection survive it too.
  - **The frame belongs to the rows, not to a box around them.** A package that no longer owns
    its children cannot draw a border around them either: the header drops its bottom edge while
    it is open and each child row carries the sides and the separator onward. The gap between
    packages is padding on the row wrapper rather than a margin, so what is measured is what is
    there.
  - **A row with focus is never taken out, and the list can be asked for a row.** Removing the
    focused row hands the focus to the document body, which is where a keyboard reorder ends. So
    the focused row is pinned and stays rendered wherever the window is, a keyboard move puts
    the focus back on the same handle afterwards, and both views offer a way back to a selected
    row — opening its package first if it is collapsed. Length is announced rather than counted:
    `role="list"` with a name, `aria-setsize` and `aria-posinset` per row
    (`docs/accessibility.md`).

  Below the threshold none of this is switched on: the list renders whole and has no scroll
  viewport of its own, so an ordinary queue looks exactly as it did. The window follows the height of
  the list itself, so a list that grows past the threshold, or whose container changes, is filled
  without a scroll (RD-1650-14).

  **Why it is no `UScrollArea virtualize`** (checked against Nuxt UI 4.11, RD-1120-14). Nuxt UI's
  virtualizer is TanStack's, and the pinned rows would fit its `rangeExtractor`, but three of the
  rules above would not hold: it decides once, when the component is set up, whether it
  virtualizes at all, so a queue that grows past sixty rows could not switch the window on, nor a
  short one stay without a scroll viewport; it places each row absolutely by a transform, so the
  rows leave the `role="list"` flow the wrapper names with `aria-setsize` and `aria-posinset`; and
  in jsdom its viewport measures zero and it renders no row, where `useVirtualRows` falls back to a
  viewport height and the component tests see every row of a short list. The own block stays
  until Nuxt UI's can be switched on and off with the length.
- **Package groups remember being open, and open or close all at once.** The queue and the
  LinkGrabber keep, per browser, which package the user opened or closed — an explicit id → open
  map (`useOpenSections`), so a package someone touched stays as it was when the default changes,
  and one nobody touched follows it. The default is a setting per list (*Interface → Display*,
  closed in the queue, open in the LinkGrabber), because the two lists are read differently: the
  queue is watched, the LinkGrabber reviewed. "Open all" and "close all" act on what the filters
  show and live in two places: one icon button in the row above the list after *Select all*, whose
  icon (`i-lucide-chevrons-up-down` / `i-lucide-chevrons-down-up`) and name follow the state —
  close all once every shown package is open — and a group of two entries in every package row's
  menu. Jumping to a row still opens its package (RD-1170-01).
- **A list with row checkboxes selects a range with Shift+click, like a file manager.** A plain
  or Ctrl/Cmd click toggles one row and sets the anchor; Shift+click — or Shift+Space on a
  focused checkbox — sets every row from the anchor to the clicked one to the state the clicked
  row now has, in the order the rows are on screen. A group row (package, folder) at either end
  brings its whole content along, as its own checkbox does; in the middle only while it is
  collapsed, because an open group's rows are in the range themselves. The anchor is a row key
  that is dropped when its row leaves the list, so a list that changed never selects the wrong
  rows. `UCheckbox` stays: it reports only its new value, so the list notes the modifier in the
  capture phase of click and keydown (`useRangeSelection`, RD-170-13). A new list with row
  checkboxes and multi-select uses the same composable.
- **A selection is counted in packages and files** (RD-1260-07, owner 2026-10-12). Wherever a
  list counts what is ticked — the list bar, the selection bar, the status bar — it names both:
  *4 packages · 11 files selected*, or *3 files in 1 package selected* while one package holds
  them; the LinkGrabber counts links and its NZB imports after them (*3 packages · 4 links · 1 NZB
  import selected*). A package counts as soon as one of its files is ticked, wholly or partly;
  only the actions on whole packages (category, priority, delete package) count whole ones, and
  their tooltips say so. Each figure takes its own plural from the catalogue (`common.units.*`,
  `useSelectionSummary`). Where the bar is narrow the figure is the number of files (links and
  imports) beside the selection's icon, both numbers in the tooltip and, in place of the bare
  figure, as visually hidden text a screen reader reads — never abbreviations like
  *4 P · 11 D*.
- **The status bar says how much is selected.** While the LinkGrabber or the queue has rows
  ticked, the transfer rail shows the count and the summed size — `4 packages · 11 files selected · 5.4 GiB` — and
  nothing when the selection is empty or the view is left. The sum runs over the selected
  files, links and NZB imports only; a package checkbox selects those rows, so a ticked
  package and its ticked children count once. A size nobody knows yet stays out of the sum,
  which is then a lower bound written `≥ 5.4 GiB`, with the number of unknown sizes in the
  tooltip; with no size known there is only the count. On a narrow rail the words go and the
  file count and the size stay. The view keeps its selection and publishes only the summary
  (`usePublishedSelection`, RD-170-14); another list with sizes publishes the same way.
- **The status bar sets how many downloads run at once** (RD-1120-22; owner, 2026-10-06). Beside
  "N running" a compact `UInputNumber` (1–32, whole, plus and minus) behind a *max* badge holds
  `max_active_files`; *Apply* or Enter saves it through the same settings write as the speed limit
  beside it (`writeSettings` in `stores/transfersSpeedLimit.ts`), a refusal is an error toast with
  the service's message, and the field goes back to the stored value. The scheduler takes it on
  its next pass; a lowered value starts nothing new until fewer run, it stops none. The bar
  follows what the settings page loads and saves. Below a 56 rem rail the control folds away, so
  the rail never takes a second line.
- **The status bar carries state, not the product** (RD-1250-06; owner, 2026-10-11). Name,
  version and *Made with ♥ in Germany* left it: they pushed the selection's count and size out of
  view. In its right half the selection keeps its width (`shrink-0`) and the volume line is the one
  cut. The version is the last line of the sidebar footer, under the connection row, in both
  states: `v1.24.0` while open, the short `1.24` on the 64 px rail (its 32 px between the paddings
  hold no more), the full form in the tooltip and in the accessible name, which contains the
  visible text. It links to *About*, where the dedication stays in the credits card; the login and
  the setup wizard, which have no sidebar, keep their signature line (`AppSignature`). Until the
  service has answered, the version the page was built as stands in, so the line is never empty.
- **A list that mixes two kinds of row orders them in one sequence, or it does not order them
  at all.** The LinkGrabber shows collector packages beside NZB imports. Packages carried a
  manual position and a handle; imports carried neither and were interleaved by creation time,
  so one row could be dragged and the row beneath it could not, for a reason no one looking at
  the screen could see. Both kinds now draw their position from a single sequence, and a reorder
  names the rows it moves together with the row they are placed behind — so a drag costs the
  same whether it happens at the top of the list or four hundred rows down. Two independent
  position sequences cannot interleave; if a second kind ever joins such a list, it joins the
  sequence rather than getting one of its own.
- **A drag starts at the handle, and only there.** The handle is
  `i-lucide-grip-vertical` in `text-muted`, the first cell of the row, `cursor-grab select-none`,
  and it is a `<button>` carrying `draggable="true"` together with a `title` and an `aria-label`
  that name both the drag and the keys, the `aria-label` with the row's name behind them, as the
  row's checkbox has it (`useRowLabel`, RD-1650-24) — one component, `DragHandle.vue`, for every list that
  reorders (RD-1120-14). The row itself is never `draggable`: a candidate row
  that was made it turned every drag across the file name into a reorder and left no way to
  select the text, while the grip beside it — the one thing that looks like an anchor — did
  nothing. The row keeps `@dragover.prevent` and `@drop.prevent` so it can be a target, and a
  nested row stops the drop from also reaching the package around it.
- **Every drag has a keyboard equivalent.** The handle is focusable and answers `ArrowUp` and
  `ArrowDown` by moving its row one step. A reordering reachable only with a pointer is not
  reachable at all for part of the audience; see `docs/accessibility.md`.
- **A refused drag says why, where the list already speaks.** Reordering is refused when the
  visible list is not the whole list — a filter is active — or when the target is out of bounds,
  such as another priority tier in the download queue. The answer is never a silent `return`:
  a gesture that visibly does nothing reads as a broken feature. In the LinkGrabber it is the
  view's notice line (`notice`). In the download list it is a warning toast that stays until it is
  closed (`transfers.warning`, RD-1220-03): the list keeps no card above it, and the row the
  refusal is about carries its own state, so the toast only has to say why. What went through
  (`transfers.notice`) is an info toast that leaves by itself; `useQueueNoticeToasts` shows both
  and takes them from the store. A failure stays a closable red `UAlert` (`transfers.error`).
  A result toast says what happened and nothing else (owner, 2026-10-10): "3 packages were
  removed", never the packages an action left alone; and a toast breaks a long word — a package
  name without a space — rather than clipping it (`uiTheme.ts`, `wrap-anywhere`).
- **A short settings list whose order decides something moves with *up* and *down*, not a
  drag** (RD-1540-02). The accounts list — a handful of rows, each carrying a switch and its own
  actions — orders the multihosters a hoster's links are offered to. Each row has `i-lucide-arrow-up`
  and `i-lucide-arrow-down` ghost buttons (`size="xs"`, an `aria-label` and a `title`) at the front
  of its action column; the top row's *up* and the last row's *down* are disabled, not hidden, so
  the column stays aligned. A move sends the whole new order and shows the list the service
  answers; a refusal is the card's red `UAlert`. One muted sentence above the list says what the
  order decides. The drag handle stays the pattern for the long queue-like lists. The card *Order per hoster*
  (RD-1540-03) moves the accounts inside each hoster's row the same way and saves each move at
  once; it is empty, with one muted sentence, until a row is added from a select that offers only
  the hosters at least two active accounts cover.
- **Pictures from a third party are a switch, and the row works without them.** An address that
  came from an indexer or a hoster is loaded by the browser, which tells that server what is on
  somebody's screen. That is a decision worth being able to reverse, so it hangs off a setting;
  and everything the row says in words stays visible when the setting is off.

- **Links that are the same file are one row, and the row says how sure that is.** A release
  page offers one episode in three qualities at five hosters. As fifteen rows the review is
  fifteen decisions about one thing, and fourteen of them end in a delete. So a mirror group
  (RD-110-18) draws as **one row — the chosen mirror's ordinary link row, on the same grid,
  with the same enqueue and the same dots** — and the other members hang under it behind the
  chevron pair with `aria-expanded`, exactly as any other expansion. Three rules come with it
  (RD-110-19):
  - **The badge in the name cell names the group *and* how it was formed, in words.** The three
    sources are not equally strong and the row is where that difference has to survive: the
    page *declared* these five links one file, two links *agreed on name and size* after the
    check, or two links merely *share a name*. The third is a proposal, so its badge does not
    only change colour — it changes the noun: `5 mirrors` against `5 possible mirrors`, in
    `warning` with a dashed outline and `i-lucide-circle-help`, and its title says what the
    evidence actually was and that it may be wrong. Colour alone would make a guess look like a
    fact to anybody who does not see the difference, which is the "state is named, not implied
    by colour alone" rule applied to certainty rather than to state.
  - **A member row is not a second candidate.** It carries no checkbox, no handle and no
    enqueue: queueing, selecting and reordering belong to the group, which is the one thing that
    will be downloaded. What it carries is its own state, its quality, its language, its hoster,
    its size, and the one action the expansion exists for — **Use this mirror**, labelled,
    because it is not self-evident. Choosing is a *pin*: it survives a regroup and the standing
    preference no longer moves that group, and the group row says so with
    `i-lucide-pin`, so a choice somebody made is never silently revised. The pin is released from
    the same menu.
  - **A group whose mirrors are all offline is still one row, and still queueable.** It wears the
    `offline` state its chosen mirror wears and the group badge says how many of its mirrors are
    gone (`0 of 5 online`), because that is the number the reader is deciding on. It is not made
    unselectable: every unhappy candidate state except `unresolvable` means *nothing good is
    known yet*, the person may still be right, and RD-101-06 holds for a group exactly as it
    holds for a link.
- **Facets over such a list choose before they hide.** Quality, language and hoster sit in the
  LinkGrabber toolbar as three selects beside the state filter, combine freely, and act on the
  whole list — but "only 1080p" is not the same act on a group as on a lone link, and treating it
  as one is how a filter starts lying. Where there is a choice, the facet *makes* it: a group
  holding a 1080p mirror shows that mirror as its chosen one, and the group stays whole. Where
  there is no choice — a lone link, or a group in which nothing matches — the facet hides the
  row. A list narrowed this way says so under the existing rule ("a list that shows part of
  itself says which part"): the toolbar prints the visible count against the total.
  Two consequences are deliberate. The facets are **the standing preference**, not a view state:
  they are stored on the server, they decide the chosen mirror of the next package that arrives
  and of every package after a restart, and a pinned group is the per-package way out of them. And
  because they decide what the queue will fetch rather than what the screen shows, changing one is
  a request, not a `computed` — the row that moves is the row the download will use.
- **Hiding hosters is a chip row of switches, and the list says what it holds back.** The hoster
  facet shows *one* hoster; hiding takes several out, which a select cannot say. So the
  LinkGrabber carries the wrapping chip row of the plugin manager above its list — one `xs`
  button per hoster with its link count in a badge — but as switches rather than one choice:
  a shown hoster is outlined with `i-lucide-eye` and `aria-pressed="true"`, a hidden one is a
  ghost with `i-lucide-eye-off`, its name struck through and `aria-pressed="false"`, and each
  title says what a click will do. The row appears once a second hoster is in the list and stays
  while anything is hidden. Under it, only while something is hidden, one line counts the links
  and the hosters they belong to and offers **Show all** — the "a list that shows part of itself
  says which part" rule with its way back beside it. The same act sits in a link's menu as "Hide
  links of <hoster>", where the hoster is noticed. It is a standing decision like the facets,
  stored on the server with them (RD-130-21), and it follows their rule for groups: a group stays
  while any member is at a shown hoster, its hidden members are its fallbacks and go to the queue
  with it, and the chosen mirror is never a hidden one while a shown one exists. What is hidden is
  neither queued nor checked, and "Clear filters" leaves it alone — it has its own way back.
- **What a LinkFilter rule hid is kept, and shown behind a switch rather than a page of its
  own** (RD-1240-09). A rule decides at intake; the link stays in its package with an outlined
  `i-lucide-filter` badge whose title says why, and the list draws it only while *Show hidden*
  — a switch in the *Filters* popover with the count in its label — is on. While one exists the
  list counts as filtered ("x of y links"), an enqueue names the links it shows, and a hidden one
  goes to the queue only when it is selected. Its menu offers *Show again*, which lasts until the
  rules are applied anew; *Apply LinkFilter* sits beside *Regroup* and answers with one toast of
  what it hid, showed and sorted in. The rules are a form-and-list card whose order is the
  evaluation order, moved with up/down arrows (no drag: the order is a decision, not a layout),
  a switch per row, and the card's *Apply to LinkGrabber* with the area export/import in the list
  heading.
- **A form that creates entries stands beside the list it feeds, never above it.** Until 1.0.6
  every settings area stacked the two, and pressing a row's pencil filled a form whose heading
  had already scrolled away — the list looked unchanged and the edit went unnoticed. The form is
  the left column, one field per row; the list is the right column, with its count beside its
  own heading; below `lg` they stack again, form first. Three signals name the row being
  edited, because one heading somewhere else is not enough: the row is outlined in `primary` and
  carries a badge that says "Editing" (a colour alone names nothing, see above), the form heading
  reads "Edit …" rather than "New …", and the focus moves into the form's first field — on a
  narrow screen that is also what scrolls it into view. `FormListLayout.vue` holds the columns
  and the list heading; `useFormFocus()` is the focus move; the breakpoint lives in the layout
  and nowhere else, so an area that needs a different split changes it for all of them.

  **One field per row governs the inside of that column too, not only the split between the two
  columns.** This was the reading that had been left implicit, and the site-rule editor took the
  other one: it kept the column and then put three `sm:grid-cols-2` grids inside it, pairing
  identifier with name, group with revision, path patterns with former hosts and the probe
  address with a date (RD-120-21). Labels and their hints are not the same length, so paired
  fields sit at different heights, and the eye is asked to jump between two columns whose entries
  have nothing to do with each other — inside a column that is already half the screen wide. A
  grid in the form column needs a reason that is about the fields themselves, such as a row of
  values that are read together and are genuinely alike; "there is room" is not one.

  **It is not the form column that makes the rule, it is the fields.** The same pairing turned up
  where there is no form and no list: `settings/interface` put language, theme, byte scale and
  byte unit into one `sm:grid-cols-2` grid, and `settings/unattended` paired two quiet-hours
  switches, the completion action with its countdown and two power-context switches — with a
  `sm:col-span-2` on the approval switch, which is a grid admitting in its own markup that the
  thing did not fit (RD-120-27). So the rule is wider than the column it was written for: **one
  setting per row on a settings page**, whatever holds it, and a `col-span` whose only job is to
  escape a grid goes with the grid.

  **What justifies a two-column grid** is a relationship the reader already has in mind — never
  free width. Three cases earn it and are meant to stay. The grid splits the *page* into two
  subjects rather than a field list into pairs, as `settings/security` does. The cells are alike
  and read together, so the second column is the reading order and not a pairing of strangers:
  a set of generated recovery codes, a row of figures in the same unit and shape. Or the cells
  are not settings at all but a display of values, like the system page's figures row. A label
  with a hint above a control is none of the three: it is a setting, and it gets its own row.

#### What a queue row may spend its width on

The download queue's package header had accumulated, in one line: the package name, a password up
to 30 characters, two badges spelling out `Complete` and `Extracted`, a file counter, a progress
bar with `100%` printed beside it, a byte total, a category select, a spelled-out priority select
and seven loose icon buttons. In a 1280 px window the name column was left **68 px** and the name
rendered as `Lieblin…` — the one thing the row exists to say was the one thing that could not be
read, and the only way to learn it was to hover. Below 1189 px it was worse than illegible: the
grid overran its container and drew text over text.

That is not seven separate mistakes. It is the absence of a rule, so here is the rule: **the name
is the row's first obligation, and everything else has to earn the width it takes from it.** A
cell earns it by saying something the reader cannot get from the row's other cells, from the rows
underneath, or from a glyph. Concretely (RD-109-30):

- **A value that has stopped being useful leaves the row.** The archive password is worth 30
  characters exactly while it still opens something; once the unpack has succeeded it opens
  nothing and goes. While the unpack is outstanding or has failed it stays, because that is
  precisely when somebody reads it.
- **A state with one unambiguous meaning is a glyph, and the word it dropped becomes its
  accessible name.** `Complete` and `Extracted` are each one idea with one icon, so the badge
  carries `i-lucide-circle-check` / `i-lucide-package-open` with the word as `aria-label` and the
  fuller sentence as `title`. This does not weaken "state is named, not implied by colour alone"
  above — the name is still there, it is simply not rendered. The same holds for `Usenet`
  (`i-lucide-newspaper`), *waiting for missing files* (`i-lucide-hourglass`), a failed unpack or
  post-processing (`i-lucide-triangle-alert` in the error colour, still the button that opens the
  steps), *not unpacked* (the same button in the warning colour, its tooltip says what to do) and *handed to <provider>* (`i-lucide-cloud`, still the link to the remote jobs): the
  word is the accessible name and the `UTooltip`, because each word pushed the name cell into the
  count beside it (owner, 2026-10-08). The stop mark (RD-1210-02) is one more: an
  `i-lucide-octagon-pause` badge in the warning colour with `role="img"`, *Stop mark* as its name
  and the sentence as its `UTooltip`, on the marked file or package row; the transfer rail repeats
  it with the marked row's name once the rail has room, and a ghost `x` beside it removes it. A
  package's "not before" (RD-1240-14) is another: an `i-lucide-alarm-clock` badge in the info
  colour, *Starts later* as its name and *Starts not before <time>* as its tooltip, drawn only
  while the moment lies ahead; *Start not before…* in the package's menu opens a dialog with the
  day (`DateField`) and the time (`UInputTime`), whose *Save* stays off until the moment is in the
  future. A package's download window (RD-1240-30) is the third of that family: an
  `i-lucide-calendar-clock` badge, *Download window* as its name and the window's spans as its
  tooltip, drawn while a window — the package's own or its category's — applies, neutral while it
  is open and in the warning colour while it is closed and the files wait; *Download window…* in
  the package's menu opens a dialog whose switch says what the package follows without one. The
  schedule's pause itself sits beside the queue's pause control as a warning badge, *Paused by
  schedule until <time>*, as the used-up account traffic does.
  Only a state whose value changes while you watch (`Post-processing 40%`) keeps its text.
- **A running count says what is scarce** (RD-1270-21). An HTTP package counts its running files
  (`· 2 active`), because a file is what takes a place there. A Usenet package's files share the
  servers' connections, and `2 active` beside two files holding all ten of them, five each, read
  as if eight were idle: its count is the connections busy for its files, an `i-lucide-cable`
  glyph and the number in the same cell and the same width, `role="img"` with the sentence as its
  name and its `UTooltip` — *10 connections: 2 files at once, 5 each*, the split `(6 + 4)` when it
  is uneven, then whether the servers' limit is reached (*All 10 connections the servers allow
  are busy* / *8 of the 20 … are busy*). While no connection is busy (verifying, repairing) the
  package falls back to `N active`. Each running Usenet file shows its own share the same way in
  its row's meta cell, each server of the chain `· N busy` beside its connection limit, and the
  hint under *NNTP connections per server* says the live split while files run. The figures are
  the rates read's (`connections` per entry, `usenet_servers`), never a second poll.
- **An ordered set of three or fewer levels is a glyph too.** Priority is an arrow up, a dash and
  an arrow down on a `size="xs" variant="ghost"` button whose name reads `Priority: <level>`; the
  levels live in a dropdown beside it and each keeps its own label. A select that spells out
  "Normal" spends 96 px stating the default.
- **A bar at 100% carries no number beside it.** The bar is already the statement; the `100%` is
  the same statement a second time, and it is the only width the bar can give back.
- **At most two controls stand outside the row's menu, and the second one has to be the control
  somebody reaches for while the work is running.** The file rows have had exactly one — the dots
  — since RD-106-12, and the package header now reads like its own children: the package's
  start/stop button, because it acts on every file at once and waiting for a menu to stop a
  running download is the wrong shape, and the dots. Copy path, extract, force-extract, segments,
  post-processing, edit and delete are deliberate acts that can afford a menu, and they keep the
  labels they carried as `aria-label`s. A menu item that had a tooltip keeps it as the item's
  `description`, which is what `UDropdownMenu`'s `descriptionKey` is for.
- **A right-click on a row opens its dots** (RD-1240-14). The package headers and file rows of
  the download list and the package headers and link rows of the LinkGrabber sit in a
  `UContextMenu` handed the very items of the row's dots — the same groups, the same order, the
  same labels — so the right-click is a shortcut to the menu, never a second menu that drifts
  from it (`rowContextMenu.test.ts` holds that). A row whose dots are empty has its context menu
  switched off, so the browser's own menu is not swallowed for nothing. The buttons beside the
  dots stay where they are; the keyboard reaches everything through the dots.
- **A panel above a list of rows may only show what the rows cannot.** The Usenet segment panel
  listed every NZB file's subject, segment tally and size, directly above the download rows for
  the same files — and the rows are the better copy, because they carry state and progress. It is
  not pure duplication, though: the raw subject (the poster's `[n/m]` ordering and the yEnc part
  spec) and the per-file segment tally including the segments that never arrived exist nowhere
  else, so the panel stays. Its size column does not, and the reason is sharper than
  repetitiveness: `NzbFileStatus.total_bytes` sums the `<segment bytes>` attributes, which is the
  *posted* article size including the yEnc overhead, while the row underneath shows the decoded
  file — so one file stood as `722 MiB` in the panel and `699 MiB` one line down, with nothing on
  screen accounting for the gap. Two unlabelled figures for the same thing are worse than one
  figure twice.

**Why a queued file does not start is a line under the row, not a state of its own**
(RD-1130-02). A file whose host has no free connection — its running files hold all six, or
as many files of it are starting — stays `Queued`, leaves its place among the parallel downloads
to a file of another host, and says so in a muted line under the row: `i-lucide-hourglass` and
*Waiting for a connection to <host>*, the shape of the next-attempt line of a file waiting to
retry. The line goes when the file starts or stops being queued. It used to start all the same and stand as *Downloading* with
0 B, a state the row could not keep.

**The wrap width is measured, and this is the measurement.** The row sits in `UDashboardPanel`'s
body (`p-4 sm:p-6`) beside a sidebar that is a slideover below `lg` and 15% of the window from
`lg` up, so what the row actually gets is about `window − 50px` without the sidebar and
`0.85 × window − 50px` with it — which is why viewport media queries had been switching columns on
at widths the row did not have. Each tier costs a fixed number of pixels and may only switch on
where the remainder still leaves the name 200 px, about 28 characters:

| tier | costs | needs a row of | which arrives at | set to |
| --- | --- | --- | --- | --- |
| two lines: name, then state | 180 px | 380 px | — (the fallback) | — |
| + state on the same line | 316 px | 516 px | 556 px | **560 px** |
| + progress | 420 px | 620 px | 670 px | 768 px |
| + size and metadata | 756 px | 956 px | 1184 px | 1280 px |

Since RD-120-53 the size column is 144 px rather than 128 px — its longest automatic figure,
`1023 MiB / 99.9 GiB`, is 137 px of 12 px mono, and `585 MiB / 10.5 GiB` was already cut at
128 — and the open sidebar has a 240 px floor, so at 1280 px the row gets about 990 px, not the
`0.85 × window − 50px` the next paragraph assumes. Measured in Chromium at 1280 and 1440 px: no
row overflows, and the name cell holds 205 px at 1280 px with the sidebar dragged to its 21 %
ceiling.

Measured in Chromium against the shipped rules in `web/src/assets/main.css`, at every window width
from 320 px to 2560 px in 4 px steps, reading `scrollWidth − clientWidth` on the row and the
rendered width of the name cell. Before: the row overflowed its container at every width from
1024 px to 1188 px, by up to 142 px, and the name was under 200 px from 1024 px all the way to
1432 px. After: it overflows at none of the 561 widths sampled, and the name holds 296 px at
1280 px, 398 px at 1024 px and 104 px at 320 px, where the row is two lines. Re-measure rather
than adjusting these by hand.

The two-line fallback is why the cells are **named** (`queue-cell-handle`, `-select`, `-expand`,
`-name`, `-state`, `-progress`, `-size`, `-meta`, `-actions`) and placed through
`grid-template-areas` instead of being auto-placed in source order: auto-placement can only fill
one track list left to right, so it can shrink a row but never break it. `PackageGroup.vue`,
`TransferCard.vue` and `CollectorCandidateRow.vue` carry all nine, and a test in each asserts
it, because a row that quietly loses a cell stops wrapping and starts overlapping again. The
chevron in `-expand` is therefore a `UButton` of its own, not the trigger of a `UCollapsible`:
the collapsible's root would wrap the cell and the panel together and take both out of the grid.

**The data columns' widths are the viewer's; the name's floor is not** (RD-191-11). The download
list and the LinkGrabber carry a column header — `QueueColumnHeader.vue`, one more `.queue-row`
with the same nine cells, so a label sits over its cell at every tier and a hidden cell takes its
label along; below 560 px, where there are no columns, it is not drawn. The two lists share the
grid, not what is in it, so each list names its own cells (RD-1101-08): the LinkGrabber says *Link
state* and *Hoster · Variant* where the download list says *State* and *Category · Account*, and a
cell a list leaves empty — the LinkGrabber's progress — is drawn without a label or a handle, and
the list keeps no width for it. The start edge of each data column a list fills is a resize handle: a pointer drag with pointer capture, and for the
keyboard a focusable `role="separator"` with `aria-orientation="vertical"` and the column width as
`aria-valuenow`/`min`/`max`. The arrow keys move the edge the way a drag does — left widens, right
narrows — by 8 px, Shift by 32 px; Enter and a double click put the column back, and the header's
own menu (its actions cell, the one place both lists show at every width) resets them all. Nuxt UI
has no handle for a grid that is not a `UTable`; this one is the exception, and the menu and its
button are Nuxt UI. The widths reach the rows as `--queue-col-<column>` on the container around the
header and the list (`useQueueColumns.ts`, kept per view in `localStorage`, every access guarded),
and every row elsewhere falls back to the measured widths above. What may not move is the
accounting: a widened column is the track `minmax(default, chosen)` and the name's minimum is
`min(200px, what the defaults leave it)`, so the grid hands the name its floor first and a widened
column gives way before the name does — widening spends only name width above 200 px and never
pushes a row past its container. Each column has a floor of what its cell must still show (the
size's 137 px figure, a state badge, a shrunk category select) and 480 px as its ceiling. A
windowed list reserves its scrollbar gutter, and the header then reserves the same one, so the
edges line up with the cells under them.

**A column the viewer does not want can be switched off** (RD-1240-14). The header's menu lists the
data columns its list fills as checkbox items under *Shown columns*, above *Reset all column
widths*; a switch keeps the menu open, so several go in one visit. A column switched off keeps its
width for when it comes back: its property becomes `0px`, so its track gives everything to the
name, and `data-hidden-columns` on the same container hides its cells in the header and in every
row (`main.css`). The name cannot be switched off — it is what a row is — and the choice is kept
per list in this browser like the widths (`useQueueColumns.ts`, every access guarded).

**A package says what it is to the queue in a word, under its count** (RD-1730-06). A running and a
waiting package both read `0/11`, so the state cell has a second line at `text-2xs`: an icon and a word,
the full sentence as its `title`. At work is bold in the primary colour (*Downloading*, *Working*) with a
3 px primary edge on the row; waiting is muted with its place (*Waiting · place 3*); a held package names
its reason and never a place. The words are short enough for the column's 128 px in every language, and
below 560 px the line stands beside the count. A finished or failed package has none: its glyph or its
error count says it. `usePackageQueue.ts` decides, `PackageQueueLine.vue` draws. *Active first* is a switch
beside the filter, off by default: it moves the packages at work to the top of the view, after a sort if
there is one. Unlike a sort it leaves dragging on, because a drop on a package still has one meaning in
the queue: before that package.

**A sort of the download list is the viewer's, never the queue's** (RD-1190-16). The labels of the
download list's column header are buttons (`variant="link"`, the direction as a trailing glyph):
a click sorts by that column — name, state, progress, size, category — the packages by their
aggregate and the files inside each package by their own value, a second click turns the
direction, a third goes back to the queue order; each button says what its next click does.
Equal keys keep their queue order. Nothing reaches the server, so the view must not look like the
queue: while a sort holds, an info `UAlert` above the list says *View sorted – queue unchanged*,
by what and which way, that dragging is off, and carries *Back to queue order*. Dragging is off
because a drop has no queue position in a sorted list: the handles stay in the grid but are
hidden (`visibility`, so they leave the tab order too) and the reorder handlers refuse with the
reason. The sort is kept per browser like the widths (`useQueueSort.ts`, every access guarded);
the LinkGrabber's header passes no sort and keeps plain labels. `QueueSortNotice.vue` and
`QueueColumnHeader.vue` are the implementation.

**The LinkGrabber's link row is on the same grid, and the subscription rows are deliberately
not** (RD-110-27). The link row sits in the same panel body as the queue, so the measurement
above is its measurement too: handle, checkbox, chevron, name — the thumbnail, the file name, the
page title beneath it and the glyphs for media, torrent file count, replay approval and
missing account — then the state as a word in its own cell, the size from 1280 px, and in the
metadata cell either the hoster or, for a media link, the variant picker. Its progress cell is
empty, because a link under review has no progress; the cell stays so the grid keeps its shape.
Beside the row stand enqueue — the act the review exists for — and the dots; rename, the MP3
switch and delete are under them with their labels. The state stays a word rather than a glyph:
`check failed` needs its qualifier, and a list that mixes glyph states with worded ones reads as
two systems. **Nobody knows is not an error** (RD-1640-02): a link that could not be checked
(`unsupported` in the API) is `unknown` in the neutral colour, its message in the muted one, and the
package counts it apart from failed checks; red stays for a check that failed and a file that is
gone. A size nobody measured prints nothing, not a dash.

**A mirror group's row is that same row and costs no extra tier** (RD-110-19). The group badge
goes into the name cell beside the media, torrent, consent and account glyphs — it is one more
shrink-0 badge on a cell that already holds four — and the mirror chevron takes the expand cell
the link row already has, because a link that is a mirror group and a link with a torrent tree
are never the same link. The member rows are the same grid with the handle, select and progress
cells empty and a left indent, so the name column of a member starts where the group's name
column starts and the list keeps one reading edge from top to bottom. Nothing in the group needs
a column of its own: quality and language are already what the member's name says, and the hoster
is already the metadata cell.

The subscription list and the hit rows under it cannot use `.queue-row`, and the reason is the
measurement itself: the grid switches its tiers on by *window* width, computed for a row that
spans the panel body, while `SubscriptionsView.vue` draws its rows in `FormListLayout`'s list
column — half the panel from `lg` — and `SubscriptionItemRow.vue` is drawn there and in the
LinkGrabber's review drawer. At a 1280 px window that column gives a row about 470 px, less than
the 516 px the second tier needs and half of what the last one needs; the grid would switch on
cells the row has no room for, which is the overflow RD-109-30 removed from the queue. Giving
these rows their own grid with its own tiers would be a second copy of the accounting. So they
keep their wrapping line and take the one figure from it that matters: **the name claims the
200 px the accounting reserves for a name** (`grow shrink basis-[200px] min-w-0`, so it may
still shrink within a line it shares), and whatever does not fit beside that wraps under it
instead of squeezing it — before this the title was the one item allowed to shrink to nothing.
Making `.queue-row` measure its container rather than the window would let every row share
it; that is the way to unify them, and it re-measures the queue, so it is its own job.

What the subscription row spends its line on: the chevron first, as every other expandable row;
the name; the kind and the mode as glyph badges with `role="img"` and the word as their name and
title — each is one idea with one icon; the enabled switch, which *is* the row's state (a
boolean that takes effect at once is a switch, and the `Disabled` badge that stood beside it said
the same thing a second time); then check now, which stays outside the dots because it has to
show its own busy state for the length of the request, and the dots with edit, duplicate and
delete. The hit row keeps `Queue` and `Dismiss` beside it with their labels — two controls,
which is the limit, and enqueue is on the list of actions that need a label — and says why a
hit was skipped in a line under the row rather than in it, exactly as the link row prints its
check error, because a sentence in the row is taken from the title.

**The two file trees are not a `UTree`** (RD-1110-12, checked on Reka's `TreeRoot`
2026-10-05). `RemoteFileTree` and `TorrentFileTree` build their rows themselves — indented by
depth, a chevron button per folder — because `UTree` cannot carry what a row holds. Its row is
one `treeitem` whose click selects and opens: a click on a checkbox or the priority select
inside it selects the row in the tree's own model as well, and on a folder the priority select
folds it away. That model is a list of selected items, while the server stores exclusions and
priorities per file; a range is Shift+Arrow from the focused item, not Shift+click or
Shift+Space from the anchor of `useRangeSelection`; and checkboxes and selects inside a
`treeitem` are controls nested in a control. The trees stay hand-built, with the range
selection, tri-state folders and per-file priorities of the rules above.

Reference implementations: `PackageGroup.vue` for expansion and row actions,
`NotificationRules.vue` and `AutomationView.vue` for confirmed deletion,
`SettingsRemoteJobsCard.vue` for a deletion that reaches past this machine,
`SettingsAccountsCard.vue` for a mixed row with both labelled and icon-only actions,
`SubscriptionItemRow.vue` for a row with a thumbnail and a shared detail block that wraps
under its title, `CollectorCandidateRow.vue` for a leaf row on the shared grid,
`QueueColumnHeader.vue` for a column header with resizable columns on that grid,
`RoutingCategories.vue` for a form beside its list with the edited row marked.

### Figures in Texts

A figure reads in the interface language, like the field it was typed into (RD-1480-16).

- **No `toFixed` and no `%` or unit in a template.** `formatBytes`, `formatRate`, `formatPercent`,
  `formatRatio` and `formatFixed` (`web/src/utils/format.ts`) print it, over the named formats of
  `i18n/formats.ts`. Measured figures carry no thousands separator: the columns are as wide as
  `1023 MiB`.
- **The unit has one source**, `common.byte_units` through `unitName` (`utils/units.ts`): `MiB` is
  `Mio` in French. `NumberWithUnit` translates its `unit` itself.
- **A counter is passed as a number**, `t(key, { count }, count)`. From 1000 on `i18n/plurals.ts`
  groups `{count}` and `{total}`; French counts 0 as singular, so a two-part message names
  `{count}` in its singular too.
- **Names sort with `compareText` or `compareNatural`** (`utils/collation.ts`), never with a
  `localeCompare` that leaves the language to the browser.
- **"Label: value" is `common.text.labelled`, a quoted text `common.text.quoted`**: French puts a
  space before the colon, and every language has its own quotation marks.
- **A limit in a graph is a dashed line in the warning colour, named in the graph's head** beside a
  piece of the same dashed line (RD-1730-07, `SpeedHistoryChart.vue`), so neither colour nor position
  has to explain it; the graph's accessible name says it too. The line keeps the limit each moment
  had — a step where it changed, a gap where there was none — and always lies inside the scale.
  Without a limit there is neither line nor label. A small graph without a head draws none and says
  the figures in its tooltip.

### Number Fields

Every number a person types is a `UInputNumber`, never a `UInput type="number"` (RD-1110-10). It
parses and formats in the interface language — German and French type and read `1,5` — holds
`min` and `max` itself, and hands its model a number rather than the text.

- **The kind of number sets the format** (`web/src/utils/numberInput.ts`): `WHOLE` for counts,
  durations and days, where a typed fraction rounds; `PLAIN` for ports, versions and priorities,
  whole and without a thousands separator; `DECIMAL` for sizes in MiB or GiB, two places; `RATIO`
  for seed ratios, three. A field with decimals sets `:step-snapping="false"`, or the default step
  of 1 rounds 1,5 to 2.
- **The unit is attached to the field** (RD-1140-08): `NumberWithUnit` (`unit="MiB/s"`) sets the
  `UInputNumber` and an outline `UBadge` with the unit in one `UFieldGroup`, so the unit ends the
  field it belongs to. It is never the `hint` of the `UFormField`: the hint stands at the right end
  of the label row, and with two fields side by side and long descriptions `MiB` landed in the
  middle of the card and `s` at its edge, far from either field (`nuxtUiFirst.test.ts` refuses a
  unit as a hint). A field without a `UFormField` takes the same group. A size is typed in MiB or
  GiB through `byteModel` and stored in bytes; no field asks for raw bytes.
- **Empty is decided per field.** The field reports an emptied value as `undefined`. An optional
  field — the DTO's `Option`, read as *inherit*, *unlimited* or *no limit* — sends `null`, through
  `orNull` or a byte model, never a key the body drops. An obligatory field carries `required`: in
  a `<form>` the browser holds the submit; the settings document's save button is disabled and
  says *A number field is empty* while one of its plain-number fields is (`emptyNumberFields`); a
  form whose fields sit outside a `<form>` checks with `isNumber` before it sends.
- **No plus and minus, except on a count one clicks.** `uiTheme.ts` turns the stepper buttons off
  for every field: a number is typed, and the arrow keys and the wheel still step. A count a person
  typically clicks — parallel downloads, connections, chunks, retries, rounds — names `increment
  decrement` and shows them, because there a click or two is quicker than typing; the range may be
  wider than 32 steps (retries go to 100). On a port, a timeout in seconds or a retention of
  500 000 records the buttons offer a step nobody takes and cost the field a third of its width at
  390 px.
- **The number fields of one group look alike** (RD-1140-08). A card or a block of fields under
  one switch is a group: all of its number fields show plus and minus, or none does. A group of
  counts shows them on every count; a group that mixes a count with a duration, a size or a port
  shows them on none, the count included.

### Recording a Key Combination

A keyboard shortcut is pressed, never typed (RD-1180-03, `ShortcutField.vue`): the field shows the
combination as `UKbd` keys in the names of the platform it runs on (Ctrl/Alt/Win, Cmd/Option on a
Mac; the agent's report says which, the browser is the guess before one arrives), and three
buttons stand beside it.

- **Record** listens on its own button for the next combination with a key that is not a
  modifier, and takes it the moment it is complete. Esc ends the recording without a change;
  Tab is not caught, so the keyboard never gets stuck in the field. A screen reader hears that it
  is listening (`aria-live`), and the button is `aria-pressed` while it does.
- **Reset** brings the built-in combination back and is disabled while it is set; **No
  shortcut** clears the field and is disabled while it is empty. A command without a built-in
  one (Quit) resets to none.
- The fields of one card are saved together, because a combination is judged against the others:
  a duplicate is pointed out before anything is sent, and a refusal of the service
  (`capture.shortcut_*`) stands under the field whose command it names. What only the operating
  system can refuse — another program holds the keys, a Wayland session takes none — is the
  agent's report, shown as one alert above the fields.
- A switch on the same card that the person expects to act at once (pausing clipboard watching)
  saves on its own, like the tray's entry; it never waits for the shortcut save.
- **Every tray function is shortcut-capable** (owner, 2026-10-10, RD-1240-24): a new entry in the
  desktop agent's tray menu that a click can choose comes with its `CaptureCommand`, its field on
  this card and its name in the MCP description, and has no shortcut by default. A pressed
  shortcut obeys the entry: where the entry would be greyed out or refused, the shortcut does
  nothing and says why. Only the read-only lines (status, server, the pairing hint) have none;
  `crates/rd-capture/src/tray_menu.rs` lists the entries and its test holds the rule.

### Pick Lists of Things You Create

A field that picks one of the things the person created — categories, accounts, proxies,
authentication and cookie profiles, remote credentials, S3 profiles, notification targets,
indexers, scripts, storage roots, bandwidth profiles, stream channels, a package's files — is a
`SearchableSelect` (RD-1180-02). Such a list grows with the installation: the owner's category
list ran from *Downloads HDD-2* to *Serien HDD-4* and had to be scrolled.

- **Short, it is the plain select.** Below eight entries `SearchableSelect` is the `USelect` it
  replaced, type-ahead included; a search field over four entries is one more field to pass.
- **Long, it searches.** From eight entries on it is a `USelectMenu` with its search field
  (*Search…*, *Nothing found* when nothing matches): a match anywhere in the label, in any case
  and without accents — *hdd-4* finds *Serien HDD-4* — the first match highlighted as you type,
  Enter picks it. A letter typed on the closed field opens it with that letter already searched.
- **The caller changes only the tag.** Size, width, placeholder, `aria-label`, `disabled` and the
  model (the item's `value`) are those of the `USelect` it replaces.
- **Fixed lists stay `USelect`**: priority, mode, language, unit, filter, kind — entries the code
  names, never more than a handful. `ownedLists.test.ts` fails on a `USelect` whose items name a
  thing you create and holds every converted place; a fixed list whose name says otherwise (a
  *kind* of proxy, the update *channel*) is named there with its reason.

**Hidden from the selection.** A thing you create may be kept out of the pickers that assign it
by hand while everything automatic still uses it — a category switched off under *Show in the
selection* (RD-1260-03). The rules:

- **Only hand assignment hides it.** A picker that puts an entry into the thing now
  (`pickableCategories`) leaves it out; a picker that configures automation — a rule, a
  subscription, a hotfolder, a filter — and every list filter offer the whole list.
- **The current value always shows.** An entry already in a hidden category shows it in its
  picker, in its place in the list, so the field never stands empty; that makes it no more
  selectable for the other rows.
- **What applies by default cannot be hidden.** The switch is on and disabled while the default is
  on, its description says why, and the service refuses the combination with a stable code.
- **The list says so.** The row carries an outlined *Hidden* badge with an eye-off icon beside
  the *Default* badge.

### Regex Diagram

The regex editor (`RegexEditorModal.vue`) draws its pattern under the input as a diagram
(`RegexDiagram.vue`, RD-1140-06), so a pattern can be read before it is saved.

- **The service parses, the interface draws.** The structure is the tester's answer
  (`structure` of `POST /api/v1/category-rules/test-regex`, parsed with `regex-syntax`, the grammar
  the rules run with), never a JavaScript regex library, which reads classes and flags otherwise.
  It follows the input with the samples' debounce; while a newer pattern is on its way the old
  diagram dims.
- **One row of boxes joined by lines**, a dot at each end. Text is one mono outline badge per run
  of characters; placeholders (*Any digit*, *Any character*, Unicode and ASCII classes) are
  secondary subtle badges; anchors and boundaries (*Starts with*, *Ends here*, *Word boundary*) are
  neutral soft badges; flags a warning badge with *From here on*.
- **Frames carry structure.** A group is a dashed primary frame labelled *Group #n* (with its name,
  or *not captured*); alternatives, a character class and a set operation are a bordered stack
  labelled *One of* / *None of*, one row per member. Anything repeated has ↻ min–max under it
  (`↻ 0–1`, `↻ 1–∞`, `↻ 3`), a lazy repetition adds its word.
- **Never wider than the dialog.** The frame scrolls sideways (`overflow-x-auto`, keyboard focusable)
  and the drawing keeps its width (`w-max`); the page itself never scrolls at 390 px.
- **Read out as steps.** The drawing is `aria-hidden`; the same structure is an `sr-only` ordered
  list in the frame: *Starts with*, *then Text “http”*, *then Text “s” (optional)* …
- **Instead of a diagram**: an invalid pattern shows the compiler's error in the error notice; a
  valid pattern past the depth or node limit says so in one muted line (the code
  `category_rule.regex_structure_limits`).

### Message Templates

A notification rule's own title and text (`NotificationTemplateFields.vue`, RD-1280-02) are the
pattern for any field a person fills with `{placeholder}` holes.

- **Optional and said so.** Both fields start empty; the description says that empty sends the
  built-in wording and how a placeholder and a literal brace are written. The list row of a rule
  with its own wording carries a subtle *Own wording* badge.
- **The service's table, not a copy.** The placeholders come from the service with a sample value
  each; the editor offers only those the chosen events fill, as small outline mono buttons in a
  named group, each titled with what it holds. A click puts it at the caret of the field last in
  focus, replacing a selection there (RD-1290-03): the field remembers its caret when it loses
  focus, gets the focus back with the caret behind the placeholder, and a field never focused takes
  it at its end; an insertion that would pass the field's `maxlength` is left out. When a chosen
  event arrives in bursts (download started, links added), one more muted line says that a burst
  is one notification filled when it closes, and that `{file}`, `{package}` and `{category}` are
  filled only for a single download (RD-1291-01).
- **A preview under the fields**, in a bordered box (`aria-live="polite"`), with the sample
  values: a placeholder the chosen events do not fill is empty there as it will be in the
  message, and a part left empty shows the built-in wording. A rule for bursts alone previews the
  service's sample burst of three, so its file stays empty there as it will.
- **Wrong before the save.** A name that is no placeholder or a brace out of place is the field's
  error at once, in the words the service's refusal uses; the save is checked again.

### Empty States, Notices, Opening and Dividers

The four building blocks the audit of 2026-10-05 found drawn by hand all over the interface are
Nuxt UI's (RD-1110-11):

- **Empty state.** A `UEmpty`. Its frame is the dashed outline the theme in `web/src/uiTheme.ts`
  gives every one (`border-dashed border-muted` on Nuxt UI's `naked` variant), and its padding is
  Nuxt UI's own — one spacing for all of them, where 24 hand-drawn boxes had four. The sentence is
  its `description`; a view's empty state adds an `icon` and a `title`, and the way out is a
  button in `actions`. `signal-grid` stays a class on the ones that carried it (the queue, the
  LinkGrabber, the Usenet servers and indexers); `DataState` frames its loading panel the same way,
  and what a caller hands it for "nothing here" is a `UEmpty` too, never a muted `<p>` — the guard
  test counts the paragraph as `empty-paragraph` (RD-1120-14), and the same paragraph anywhere
  else in place of an empty list as `empty-list-paragraph` (RD-1280-10). A muted line that tells
  what an empty list means for the rest of a form is a hint, not an empty state, and stays a line
  beside its control: no time span means downloads at any time, no step means the category runs
  none, and a field with nothing to choose names where its first entry is added.
- **No direction that only one layout keeps.** An empty state or a hint names no "above",
  "below", "left" or "right" that is true in one layout only: `FormListLayout` puts the form
  beside the list from `lg` and above it below `lg`, so it says "with the form"; something in
  another tab is named by its tab (RD-1120-03). A field of the same card, which stands above or
  below in every layout, may still be pointed at by its place.
- **Notice.** A box that tells the reader something — a warning to act on, a secret shown once, a
  state worth knowing — is a `UAlert`, `subtle`, in the colour of its meaning; `subtle` is the
  theme's default (`web/src/uiTheme.ts`), so only a `soft` or `outline` one names its variant. A heading is its
  `title`, the rest its `description` or, where it holds controls, its `#description` slot; an
  action goes into `#actions`. UAlert sets no role, so an error notice that answers an action names
  `role="alert"` itself (`errorNotices.test.ts`, RD-1480-17); a state the page opens with does not.
  A progress bar is named by `get-value-label` — an `aria-label` on `UProgress` lands on a wrapper. A line that says what went wrong with
  one field or one row stays text beside it; the feedback of a form is a `UAlert` above it
  (*Forms Share One Shape*).
- **Opening and closing.** What opens and closes is a `UCollapsible` with a `UButton` as its
  trigger, never a `<details>`; the button carries `aria-expanded` itself as well (Reka sets it
  in the browser, a component test's stub does not). A toggle among a row's other cells — the
  history, audit and log entries, a subscription and its hits, a remote job, the licence lists —
  puts its `UCollapsible` into the row with `class="contents"`: the trigger keeps its place, and
  the panel is the row's last line, `basis-full`, with an `order-*` where the row reorders its
  cells, so it opens directly under the row it belongs to. Besides the queue's grid rows (above),
  two LinkGrabber groups keep a chevron `UButton` with `aria-expanded`: the NZB import and an
  indexer's review group, whose header carries the group's own actions and whose open part is a
  block of its own under it, with a footer, and for the NZB a second trigger on its failure
  badge; a collapsible would take the header's actions into its trigger or that block into the
  header.
- **Dividers.** A line between the sub-sections of a card is a `USeparator` — the theme draws it
  in `border-muted`, the hairline the hand-drawn `border-t` was — and the spacing the
  `border-t … pt-N` carried moves to its margins or is left to the parent's `gap` or `space-y`.
  The lines between a list's rows stay `divide-y`.

### Known Deviations

Where a component does not follow a rule yet, `web/src/nuxtUiFirst.test.ts` names it with its reason
(`ALLOWED`, `MAX`). That list only shrinks; a new exception is a decision, not an entry.
