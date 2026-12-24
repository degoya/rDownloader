# Writing an rDownloader plugin

A plugin is a signed WebAssembly component. It runs in a sandbox with no file system, no
processes and no WASI, and reaches exactly the interfaces its manifest asks for — nothing is
granted implicitly and nothing can be requested at run time.

There are twelve kinds, built against thirteen worlds, and every world has a scaffold, one per
`--type`:

| Type | What it does |
| --- | --- |
| `resolver` | Turns a hoster link into a downloadable URL and checks whether links are alive |
| `transfer` | Carries the bytes of a protocol the application does not know |
| `intake` | Turns text and URLs the built-in scanner does not understand into LinkGrabber candidates |
| `intake-mirrors` | An `intake` parser that also states every source of a file, ranked and with its hashes |
| `auth` | Signs an account in through the provider's own flow, without a password being typed here |
| `oauth` | Signs an account in by OAuth redirect or device code, and renews the token afterwards |
| `crawler` | Turns one address — a cloud folder, a directory share — into the files behind it |
| `enricher` | Adds metadata to a link before it is downloaded |
| `notifier` | Delivers notifications to one more destination |
| `postprocess` | Runs one more step after a package has been downloaded |
| `storage` | Uploads finished packages somewhere |
| `remote-job` | Runs a job that lives at a provider and outlives the call — a magnet at a debrid account |
| `stream-transform` | Answers with an address *and* how its bytes become a file — for a provider that encrypts on the client and keeps the key in the link |

`intake-mirrors` is not a type of its own: its manifest says `plugin_type = "intake"`, and the
world in `Cargo.toml`, `intake-mirrors-plugin`, is what adds the `mirror-sets` export the host
looks for.

Each scaffold is a small, working plugin of its type rather than a set of signatures: it does
something a real plugin of the type does — a PIN sign-in, a resumable chunked upload, a CRC-32
over a package, a key read out of a link's fragment — with the promises the host makes to that
type written at the top of `src/lib.rs`. They are what shapes the code, so they are worth reading
before changing it. Everything that can run without a WebAssembly toolchain lives outside the
component, and `src/guest.rs` — the translation into the WIT vocabulary — exists only on
`wasm32`, so `cargo test` runs every scaffold's unit tests straight away. Each carries a
`CHANGES.md` for its release notes, a `## <version>` section per version in one to three
sentences for the people who install it, and a `README.md` pointing at the section of the
[plugin reference](https://github.com/degoya/rDownloader/wiki/plugin-reference) for its type and
at its page in the handbook's *Plugin development* section, which walks from the scaffold to a
signed package in a repository of your own — the resolver's is
[Writing a resolver plugin](https://github.com/degoya/rDownloader/wiki/resolver-plugin). The
reference's last part, *The contract*, is generated from the WIT by `scripts/wit-reference.sh`.
CI scaffolds, builds, tests, packages and runs conformance on every one of them against the
current contract, and `scripts/check-sdk-templates.sh` fails when a world of the contract has no
scaffold, a scaffold lacks its `README.md` or `CHANGES.md`, or a template's `wit-bindgen`,
`api_version` or `min_app_version` (the first release that accepts that `api_version`) or the
release the workflows in `ci/` pin disagree.

The `stream-transform` scaffold is the one to read for a provider whose files are ciphertext:
[Stream transforms](https://github.com/degoya/rDownloader/wiki/plugin-reference#stream-transforms)
in the plugin reference describes the world, the primitives the host implements and the
properties an author has to write against. Two of them the scaffold shows in code: the key rides
in the link's fragment, so the file host goes into `secret_fragment_domains` — or intake strips
the key before `resolve` is ever asked — and the key never goes into a request.

A resolver whose service wants the account's credential on the download itself, not only on its
API, says so in the manifest's `[provider]` table; the plugin never sees the value.
`transfer_auth = "basic"` sends it as an `Authorization` header. `transfer_auth = "query"` with
`transfer_query = { username = "userid", secret = "apikey" }` adds it to the address as the two
parameters named there, over HTTPS and only to the exact hosts in `secret_domains`: `resolve`
returns the address without them. A redirect the service itself wrote them into is followed as it is,
over HTTPS only. The second form needs `min_app_version = "1.63.0"`; which answers
count as an error and what happens at a redirect is in `docs/plugins.md`, section "Sending a
credential you never see".

## Start

```bash
rdownloader plugin new --type resolver --out ./myhoster
cd myhoster
cargo build --release --target wasm32-unknown-unknown
wasm-tools component new target/wasm32-unknown-unknown/release/myhoster.wasm -o target/myhoster.wasm
```

`plugin new` reads the templates from `sdk/templates`, so run it from a checkout of this
repository or from a directory that holds a copy of that folder; a release binary on its own
does not carry them. The directory name becomes the crate name and the manifest's provider
slug; `--name` sets a different one. The scaffold needs the `wasm32-unknown-unknown` target,
which `rustup target add` installs, and `wasm-tools` 1.261.0 — the version the bundled plugins are
made with, `cargo install wasm-tools --version 1.261.0 --locked`. `cargo build` makes a core
module that carries the world `src/guest.rs` generates; `wasm-tools component new` turns it into
the component, with no WASI adapter, because a plugin imports nothing but the contract.

The scaffold compiles, packages and passes conformance before you change a line of it — so the
first failure you see is about your code and not about the setup. It brings its own copy of the
WIT contract in `wit/`, so nothing about the build needs a checkout of rDownloader, and its own
Ed25519 key pair in `plugin-signing.key`, which belongs in your secret store and not in version
control. `plugin new` writes a `.gitignore` before the key, listing `plugin-signing.key`,
`target/` and `*.rdplug`, so a first `git add .` in the scaffold leaves the key out; keep those
lines when you edit the file.

```bash
rdownloader plugin package --manifest manifest.toml \
  --component target/myhoster.wasm \
  --locales locales --key plugin-signing.key --output myhoster.rdplug
rdownloader plugin conformance myhoster.rdplug --json
```

`--key` may be left out when `RDOWNLOADER_PLUGIN_SIGNING_KEY` holds the PEM text, which is how
the CI workflow below signs. `--development` writes an unsigned package instead; only
`serve --plugin-development-mode` and `verify --development-mode` accept one, so it is for a
local test and never for a release.

The `oauth` scaffold carries the most logic of all: a full authorization-code flow with
PKCE **and** a device-code flow beside it, including SHA-256 and base64url written out in `src/pkce.rs`, because a guest has no WASI
to borrow them from. The PKCE verifier and the `state` are built from `host.random-bytes` — 32
bytes of operating-system entropy each, drawn separately — and from nothing else. A value
computed from the clock and the account id, which an earlier version of this scaffold used, is
one anybody holding those public inputs can recompute, and a recomputable verifier defeats the
whole point of PKCE. An empty answer from `host.random-bytes` is a refusal: fail the sign-in on
it. As in every scaffold, `cargo test` runs its unit tests straight away:

```bash
rdownloader plugin new --type oauth --out ./myprovider
cd myprovider && cargo test
```

It ships serving both ways in — `oauth_flows = ["redirect", "device"]` at the top of
`manifest.toml`, above the first `[table]` header, or TOML makes it a key of that table. Delete
the entrance your provider does not offer, from the manifest and from `src/guest.rs` alike: the
host calls only what the manifest names, so there is no stub to keep working. A manifest that
leaves the field out serves the redirect and nothing else.

Read [OAuth providers](https://github.com/degoya/rDownloader/wiki/plugin-reference#oauth-providers) in the plugin reference before changing it — especially the three
rules the flow turns on: a provider that refuses ends the sign-in while one that cannot be
reached must not, "not confirmed yet" is waiting rather than either, and nothing a provider
wrote is ever repeated verbatim.

The `crawler` scaffold arrives with a breadth-first walk
of a folder tree with its own limits on depth, breadth and cycles, an address matcher that
claims narrowly, and a listing reader — none of which needs a WebAssembly toolchain, so
`cargo test` runs twelve unit tests in a fresh scaffold here too:

```bash
rdownloader plugin new --type crawler --out ./myfolders
cd myfolders && cargo test
```

Read [Folder crawlers](https://github.com/degoya/rDownloader/wiki/plugin-reference#folder-crawlers) in the plugin reference before changing it. The two
rules that matter most: the walk bounds itself rather than leaning on the fuel budget, and an
empty or unreachable folder is a failure with a stable code — never an empty list, which would
create a package with nothing in it.

The `remote-job` scaffold is the one to read if you are writing for a debrid provider. A remote job is work that happens at somebody else's provider and
outlives the call that started it: a magnet handed over answers with an identifier, not a file,
runs for minutes or hours, stops half-way until a person has said which files they want, and
stays in the account afterwards. Seven short calls carry it — `claims`, `identify`, `submit`,
`adopt`, `poll`, `choose`, `discard` — and **none of them waits**. The row, the remote
identifier, the clock, the person's answer and the restart belong to the host. Ask
`awaiting-choice` only if your provider keeps the answer, because the poll after `choose` has to
read the answer back from the provider. The host never hands it to the guest again, and a
question asked a second time ends the job under `remote_job.choice_not_kept` (RD-120-35).
`cargo test` runs twelve unit tests in a fresh scaffold here too:

```bash
rdownloader plugin new --type remote-job --out ./myprovider
cd myprovider && cargo test
```

Read [Remote jobs](https://github.com/degoya/rDownloader/wiki/plugin-reference#remote-jobs) in the plugin reference before changing it. The two rules that matter
most: `identify` never makes a request and never invents a key — it is derived locally, the host
writes it down before it asks the provider for anything, and a unique index on it is what makes
a duplicate submit impossible at a provider whose submit is not idempotent; and `discard` is
reached from one explicit, confirmed request and never as a side effect, because what rDownloader
did not put in somebody's account on its own it does not take out on its own.

The scaffold derives that key the way BitTorrent does — the info hash of a magnet or of a
`.torrent` file's `info` dictionary, in `src/source.rs`, with SHA-1 written out in
`src/digest.rs` so the only dependency stays `wit-bindgen`. If your provider keys its jobs by
something else, replace those two modules and keep the two properties: derived without a
request, and the same for the same content every time.

## Translations

The scaffold ships `locales/en.json`, and English is the one language a localised plugin must
carry: a package with any locale file and no `en.json` is refused. The web interface is offered
in German, English, Spanish and French, and the bundled plugins ship all four as `de.json`,
`en.json`, `es.json` and `fr.json`; a language the plugin lacks falls back to English. The keys
and what they name are in [Translations](https://github.com/degoya/rDownloader/wiki/plugin-reference#translations).

The label next to a provider account travels the same way as a failure: `account-status.label`
is a list of `label-part { code, params, message }`, and the interface translates each part —
active language, then English, then the `message` text — and joins them. The scaffold answers
with `plugin.account.premium_unchecked`, one of the core codes every installation translates
(`plugin.account.user`, `premium_until`, `premium_lifetime`, `premium_expired`, `cookies`,
`signed_in`, `session_active`); anything only your provider says gets a code in your own
`<slug>.` namespace and a line in each `locales/*.json`. A part without a code is refused by
the host. The full table is in [The account label](https://github.com/degoya/rDownloader/wiki/plugin-reference#the-account-label).

## What conformance checks

`plugin conformance` answers one question: would this core run your package? It verifies the
archive, the manifest and the signature exactly as installation does, confirms the ABI version
is one the core supports, checks that each of `de.json`, `es.json` and `fr.json` you ship carries
every code your `en.json` does (`locales_required`), instantiates the component against the
world its type declares, and — for a resolver (`match_url`) or a folder crawler (`claims_url`) —
asks the component itself whether it wrongly claims a link on a host nobody declares.

Every other type but OAuth answers one question of its own, without a network: a notifier
refuses an empty destination (`notifier_empty_destination`), a sign-in begun without credentials
authorizes nobody (`auth_no_credentials`), an intake parser proposes nothing for text it does not
read (`intake_unknown_input`), a transfer backend refuses a scheme it does not declare
(`transfer_undeclared_scheme`), a storage destination confirms no upload it could not reach
(`storage_unreached_verify`), a remote-job plugin claims a `.torrent` or an `.nzb` exactly when
`[extension] containers` declares it (`remote_job_containers`), and an enricher, a
post-processing step and a stream transform answer an empty input with an empty result rather
than a failure (`enricher_empty_input`, `postprocess_empty_input`,
`stream_transform_empty_input`). A trap is never a refusal. The wiki's
[Developing a plugin](https://github.com/degoya/rDownloader/wiki/developing-a-plugin#conformance)
page has the table.

It does **not** check that your plugin resolves a real link. That needs a hoster, an account and
a network, none of which belong in a conformance run. A package that passes every check can
still be wrong about its provider; the report says what was verified, not that the plugin is
good.

`--json` prints a report with one entry per check, and the command exits non-zero if anything
failed, so a CI job can gate on it without parsing output.

## Capabilities

Each grant in `[capabilities]` is one WIT interface. A component that imports an interface its
manifest does not grant is refused when it is packaged and again when it is installed, and it
cannot be instantiated at all — so asking for less than you use fails loudly at build time
rather than quietly at a user's download. Ask for exactly what you use: the plugin manager shows
your grants to the person deciding whether to install you.

The file system, other processes and the network beyond your declared domains are not
capabilities that happen to be denied. There is no interface for them.

A component that imports anything outside `rdownloader:plugin` — above all a `wasi:` interface
pulled in by a dependency — is refused the same way. `scripts/check-plugin-imports.sh` in this
repository reads the import section with `wasm-tools` and says which interface it was; the CI
workflow below runs the same check.

## Captchas

The `captcha` grant hands a challenge to the application, which either buys an answer from a
configured solver service or asks the person. Six kinds exist, and the shape of the answer
decides which call to make:

- `recaptcha-v2`, `hcaptcha`, `turnstile` — a `widget-challenge` with site key and page.
  Answered by a solver service or by the person in their own browser through the extension.
  The answer is a token.
- `image` — an `image-challenge`: the raw picture, its MIME type and an optional prompt.
  Answered by a service or typed by the person in the web interface. The answer is the text.
- `click-point` — the same `image-challenge`, but the answer is a spot in the picture:
  `click-point { x, y }` in pixels of the image as you served it. The person clicks it in the
  web interface; a service solves it as a coordinate task.
- `cutcaptcha` — a `cutcaptcha-challenge` with the widget's `site-key` (its `data-apikey`),
  the page's `misery-key` (`CUTCAPTCHA_MISERY_KEY`) and the page. Only a solver service can
  answer one; without a configured service the call ends at once with
  `captcha.cutcaptcha_needs_solver`.

`solve-captcha` returns `captcha-solution { token }` and refuses a `click-point` challenge with
`captcha.answer_shape` before anyone is asked. `solve-challenge` takes every kind and returns
`captcha-answer`, a `token` or a `point`. In `plugin-common` the same two calls are
`PluginHost::solve_captcha` and `PluginHost::solve_challenge`. Every widget page, CutCaptcha
included, must lie inside your declared domains. The full table is in
[Captchas](https://github.com/degoya/rDownloader/wiki/plugin-reference#captchas).

## CI

`ci/plugin.yml` is a reusable GitHub Actions workflow that builds, checks for accidental WASI
imports, packages, verifies and runs conformance. Copy it into `.github/workflows/`, set
`PLUGIN_SIGNING_KEY` as a repository secret holding the PEM text of `plugin-signing.key`, and
put your crate name into `COMPONENT`. It downloads `rd-pack` from the rDownloader release named
in `RDOWNLOADER_VERSION` for `plugin package`, `verify` and `conformance` — the publishing half of
`rdownloader`'s command line with the same arguments, without the service, a release file of its
own from 1.56.0 on (`rd-pack-linux-x86_64.tar.gz`) — and checks the archive against the release's
`SHA256SUMS` before it runs. The pin is the release this SDK came with, which accepts the
scaffolds' `api_version`; it is the one you bump when you build against a newer contract.

The workflow reads the repository and nothing more (`permissions: contents: read`), and its
actions are pinned to commits. Only a push to the default branch or a tag signs: the signing key
reaches that one step and no other, while a pull request — code nobody has merged yet — builds
an unsigned development package and runs the same verification and conformance in
development mode. Its artefact is `plugin` when signed and `plugin-unsigned` otherwise.

`ci/repository.yml` publishes your own plugin repository on GitHub Pages: it collects the signed
`.rdplug` files from your releases (or a `packages/` folder), builds and signs
`rdownloader-plugin-index.json` over them with `rd-pack plugin index build`, and deploys both. Set
`REPOSITORY_SIGNING_KEY` as a repository secret holding the PEM text of a key made with
`rdownloader plugin keygen --role repository`, take the `KEY_ID` it prints or choose your own, and set Settings → Pages →
Source to "GitHub Actions". It checks the `rd-pack` archive against `SHA256SUMS` and pins its
actions to commits, like `ci/plugin.yml`. An index expires after 90 days and is then refused, so the workflow
also re-signs once a month. Hosting, withdrawing a version and a lost key are in
[Running a plugin repository](https://github.com/degoya/rDownloader/wiki/running-a-plugin-repository).

## The contract

`wit/rdownloader.wit` in your scaffold is the contract, and the handbook's
[Plugin reference](https://github.com/degoya/rDownloader/wiki/plugin-reference) explains the manifest field by field. Both are versioned: `api_version` in your
manifest names the WIT package version you built against, and a core that does not support it
refuses your package rather than running it against a contract you did not write for.

The current package is `rdownloader:plugin@0.12.0` (RD-1600-05). It changes the `resolver`
world: `account-status` carries `traffic-used`, the traffic the account has used in bytes, beside
`traffic-left` -- `none` where the provider does not report it. A resolver sets it in
`check-account` when its provider says so; the account list shows it beside what is left. Every
plugin has to be rebuilt, of any world: a plugin built against `0.11.0` does not load any more and
is refused as `plugin.capability_unknown`. Rebuild it against the new `wit/`, add the field where
your resolver builds an `account-status`, and raise `api_version` together with your plugin's
`version`. A template's `min_app_version` is 1.60.0 for `0.12.0`.

`0.11.0` (RD-1250-01) changed the `notifier`
world: `notification` carries `package-path`, the folder of the finished package as the service
sees it, set for `package_completed` and `none` for every other event -- its braces made inert
like the title's, so a folder that held one is not the folder on disk. A destination setting may
now also be free text: declared without `choices` (and `multiline = true` for several lines), the
host holds it to a length and a character check when the target is saved. The `notifier`
template ignores both. A plugin of any other world builds unchanged against the new `wit/`, but
like every plugin it has to be rebuilt: a plugin built against `0.10.0` does not load any more.
It is refused as `plugin.capability_unknown` (unknown `api_version`) and stays listed in the
plugin manager. Rebuild it against the new `wit/` and raise `api_version` together with your
plugin's `version`. A template's `min_app_version` is the release the SDK came with, the
first that accepts its `wit/` copy -- 1.25.0 for `0.11.0`.

`0.10.0` (RD-190-06) changed the `postprocess` world: `step-input` carries `removed`, the
files the pipeline removed before your step ran (unpacked volumes, PAR2 files, what the cleanup
deleted), named like `files`, so a step that reads a list of files need not guess from an
extension which ones are gone on purpose; and
`complete` carries a `step-complete` record, the optional checkpoint as before plus `warnings`, a
list of `label-part`s the host shows on the step although it passed -- a code from your own
catalogue, its parameters and an English fallback. The `postprocess` template returns no
warnings.

`0.9.0` (RD-130-11) added two functions to `interface remote-job`: `cache-kinds`, which names the kinds of source your provider's cache can
be asked about (`torrent`, `usenet`, `hoster`), and `check-cached`, which answers for a batch of
sources -- one answer per query, in order, read-only at the provider, `cached`, `known` or
`unknown` and never `offline`. The `remote-job` template answers "no kinds" and `unknown`, which
is right for every provider without a cache query; [The cache question](https://github.com/degoya/rDownloader/wiki/plugin-reference#the-cache-question)
has the rules.

`0.8.0` (RD-120-36) added one case to `link-status`: `cached`, for a file your provider says it
holds in its own cache right now. That is not the same as `online`. The host shows it with the
time of the check and never as a promise, so answer it only when the provider actually said
"cached".

## License

Everything under `sdk/` — the templates and the CI workflows — and the plugin contract
`crates/rd-plugin-api/wit/rdownloader.wit` with its copies in the templates are under the MIT
license ([LICENSE](LICENSE)). The rest of rDownloader, the bundled plugins under `plugins/` and the
crates they link included, is GPL-3.0-or-later. Every scaffold carries the MIT text as its own
`LICENSE`, which covers what it came with.
