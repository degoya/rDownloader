# Build and maintenance scripts

Use these instead of retyping the commands. They carry the flags this machine
needs — above all a capped job count, because unbounded `cargo` parallelism has exhausted memory
and taken WSL down more than once.

| Script | Purpose |
| --- | --- |
| `dev.sh` | Run the service locally (`--fresh`, `--unsigned`, `PORT=`) |
| `check.sh` | CI-parity checks with the parallelism this machine survives. One mode per occasion — the table "`check.sh`'s modes" below; what each run checks and reuses: "What a run checks, and what it does not" |
| `integrate.sh` | Integrate a wave: integration worktree from `--base`, the merge drivers registered (`CHANGELOG.md` by section with new entries under `[Unreleased]` across a release too, migration pins sorted union, locale catalogues by key, the job indexes with row-only conflicts merged row by row against the base, RD-1250-02; `lib/merge-drivers/`, RD-1220-01), each branch merged (a conflict only in generated files takes our side), duplicate migration numbers and plugin ids after every merge (a tree without `crates/rd-db/migrations` or `plugins/` stops the run as an error, never "no duplicates", RD-1560-40), the preflight `check.sh --preflight` (red stops before the gate, every finding in `failures`; the job layout left to `archive-jobs.sh`, RD-1110-15), the gate `check.sh --gate` (red stops before any generator, every error in `failures`), the generators once with `web-declarations.sh` and `archive-jobs.sh` among them, stale and missing components built, then unbumped ones refused with the plugins named and `plugin-bump.sh --cascade` (asked after the build: a lock-file update changes components the question before it never saw, RD-1430-10), then `check.sh --windows` and, after its green, `--full` detached with logs, PID, status and failure list under `/tmp/claude-<uid>/<branch>/` (`RD_INTEGRATE_LOGS`), and after both are green `prune-target.sh --if-free` (RD-160-06, RD-1100-13); `--public-ci` starts `public-ci.sh <integration> --platforms windows --release-workflows` beside them, after the gate and the generators' commit, into `public-ci.log` and the status's `public-ci=` (RD-1120-06, RD-1270-10), and after `--full` derives the platforms still due from the recorded green — none more when the Rust half's local green covers the tree, else `--platforms linux,windows` — and names the list in `public-ci.log` (RD-1280-14, `lib/integrate.sh`); a `run.sh` in the log directory it did not write is moved aside to `run.sh.foreign-<time>` with a warning, its own replaced by a rename (RD-1270-17); `--merge-only`, `--no-check`, `--no-gate`, `--no-windows`; a re-run skips what is merged (RD-140-22) — and is the round after a fix: an integration branch gets no branch-level check |
| `watch-run.sh` | `<pid> <log>...`: follow a detached run by its stage starts, failures (`!!`, nextest's FAIL lines, compiler errors) and closing lines until the process ends, then judge each log by its kind: `check.sh`'s by `==> all requested checks passed`, `public-ci.sh`'s by its own green after its last opening (both lines from `lib/public-ci.sh`, RD-1300-03), any other by its last `REAL EXIT`, said so (exit 0 when all are green) (RD-1100-13) |
| `public-ci.sh` | Run the public GitHub CI on a branch before its merge: export as `ci/<branch>`, `--platforms windows` for a wave with a local Linux green, `linux,windows` without one (RD-1280-14; all three without the flag) starts `ci.yml` for exactly those (the push itself carries `[skip ci]`), wait, delete the public branch on green and on red alike (the public repository keeps no branch but `main`), fail on red; greens are recorded per runner image and tree in `.git/rd-verified-ci`, and a platform green for the tree up to documentation and version lines — the release's two migration-baseline files included, whose tests run locally on Linux (RD-1560-28) — is not dispatched again (RD-160-06), and with Linux and Windows green on record `ci.yml`'s once-per-run jobs neither (`-f jobs=[]`, RD-1120-07); the waiter asks for a run by its id once seen and keeps the last state through an empty or failed answer, the start deadline counts only until a run appears, and "all completed" is read twice (RD-1120-06), and the first failed job or run ends it at once, named (RD-1270-10); `--release-workflows` also dispatches `e2e.yml`, `recovery.yml`, `self-update.yml` and `installers.yml`, each only while no green covers it, and records their greens per file name and tree — `integrate.sh --public-ci` passes it, so the candidate finds them on record (RD-1270-10); a finished green run left on `ci/<branch>` for the same exported tree by an earlier run that ended during the wait is recorded instead of dispatched again (`RD_PUBLIC_CI_ADOPT=0` switches it off); runs already on the branch's commit before the dispatch are not waited for, named (RD-1550-01); shares `lib/public-ci.sh` with the release's `public-ci` step, which plans the release workflows the same way (RD-140-22, RD-140-23, RD-1120-07) |
| `ci-log.sh` | Read a failed GitHub run: name the failed jobs, store each log without ANSI codes and timestamps under `/tmp/claude-<uid>/ci/`, print only the `FAIL`, `error[E…]`/`error:`, `panicked`, `failures` and `##[error]` lines with their line numbers; a run id, run or job URL, or `--job <id>` (RD-140-22) |
| `test-under-load.sh` | One test, many times, on a few busy cores — what a GitHub runner is and this machine is not: `-p <crate> [--lib \| --test <binary>] <test>` (or `-- <command...>`, which builds nothing), `-n` runs (100) on `-c` cores (4) that as many busy loops occupy, `--idle` without them as the comparison; the test alone in its process as under nextest, a red first try run once more at once as CI's one retry does; the closing line counts red first tries and red retries, the commonest failures follow, exit 0 only without a red run. Linux only (RD-1580-07) |
| `ci-rust-tests.sh` | CI only: the `rust` job's nextest groups on Linux, each group's executables deleted once it ran and every group run to its end, and one `--workspace` group on Windows, which has the disk (RD-1120-07); `--no-run` builds the same for `warm-cache` (RD-120-67, RD-1100-13) |
| `ci-tree-greens.sh` | `<owner/repo> <tree> <image>... [-- <job>...]`: the runner images no successful `ci.yml` run of that very tree covers, as a JSON list, and after `--` a second list of the named jobs (or their matrix legs) no such run passed — `ci.yml`'s `gate` job asks it on a push to `main`, so a release does not run its already checked tree again; everything when GitHub does not answer (RD-191-09). `CI_TREE_GREENS_WORKFLOW` and `CI_TREE_GREENS_LEG` name another workflow and its matrix job (`e2e.yml`, `smoke`), `-- <job>...` without images asks for jobs alone (`recovery.yml`), and `CI_TREE_GREENS_UP_TO_VERSIONS=1` also counts a run whose commit (fetched, at most `CI_TREE_GREENS_FETCHES`) differs only in documentation and the version bump (`rd_tree_same_but_versions`; RD-1270-11) |
| `ci-gate.sh` | CI only: the `gate` job of `ci.yml` — the `platforms`, `check`, `jobs` and `warm` outputs, everything except on a push to `main`, where `ci-tree-greens.sh` decides for the images and the `ONCE` jobs and `components` (`CALLED`) always runs; a dispatch's `jobs` input keeps only the once-per-run jobs it names, `[]` none (RD-191-09, RD-1120-07; RD-1101-07 moved it out of the workflow); the `gate` jobs of `e2e.yml` (its images, `ONCE='[]'`) and `recovery.yml` (no image, its one job as `ONCE`) run it too (RD-1270-11) |
| `ci-platform-smoke.sh`, `ci-platform-smoke.ps1` | CI only: the `rust` job's platform steps (composite action `platform-smoke`) — `launcher-syntax`, `macos-helper`, `portable`, `homebrew`, `scoop-manifest` in bash, `launcher-args`, `executables`, `portable`, `scoop-zip`, `scoop-install` in PowerShell — and `optimised`, the `docker` job's launcher smoke (RD-1101-07) |
| `defender-scan.ps1` | Windows, elevated: Microsoft Defender over files and directories (each `.exe`, `.msi`, `.dll`, `.zip`) with `MpCmdRun -Scan -ScanType 3 -DisableRemediation` (exclusions ignored, archives opened, nothing quarantined) after a signature update, the engine, signature and protection state printed first; one line per file `clean`/`THREAT <name>`/`ERROR`; 0 clean, 1 a threat, 3 nothing trustworthy (no Defender, scan error, `-SelfTest` missed EICAR); `-Report` prints and exits 0, `-Release <tag>,...` downloads and unpacks those releases' Windows zips and MSIs (`gh`, `msiexec /a`), `-EnableCloud` turns on cloud lookups on a throwaway runner — `ci.yml`'s `rust` job on Windows and `release.yml`'s `msi` job before `publish` (RD-1400-07) |
| `ci-channels-gate.sh` | CI only: the `gate` job of `channels.yml` — a dispatch's `expect_version`/`upgrade_from` checked, a green Release run of a plain tag checked against its version and upgraded from the plain release before it (RD-180-06, RD-1120-07) |
| `ci-published-repo.sh` | CI only, as root in a fresh container: `apt\|dnf <base-url> [<expect>] [<from>]` installs from the published apt or dnf repository as its README says, waits for the expected version, upgrades from `<from>` when kept, starts the service as a user before and after, and removes it with the database kept — `channels.yml`'s `repository` job (RD-180-10, RD-1120-07); the service's log goes to a folder the user made, the dnf metadata is read with `-y` so the repository's key is imported (RD-1130-05); a service that never answered or did not stop is ended with the script (RD-1660-08) |
| `ci-brew-serve.sh` | CI only: `channels.yml`'s `homebrew` job starts the service with `brew services` up to `/api/v1/health` and stops it; 0 when it answered, 3 for `keychain_interaction_refused` on macOS after an upgrade (`--upgraded`, expected until RD-200-01, with a notice), otherwise the diagnostics below and 1 (RD-1230-01) |
| `ci-brew-service-diagnostics.sh` | CI only: what `brew services`, launchd or systemd, the process table, port 8710, the kegs, the code signature and the system log know about the `rdownloader` service, then the service stopped and the binary started in the foreground from its working folder for 20 s — `ci-brew-serve.sh` runs it when the service does not answer; prints only, never fails (RD-1130-05, RD-1200-02) |
| `ci-plugins.sh` | CI only: the plugin steps of `ci-components.yml` and `release-plugins.yml` — `list [--examples]` (step outputs), `imports [--annotate]`, `package-dev`, `templates`, `scaffolds`, `conformance`, `package-signed` (RD-1101-07); `hand-over`, `digest` and `take-over` carry the components and the packager from the jobs that build them to the one that signs, held to their SHA-256 (RD-1480-14) |
| `ci-flaky.sh` | `[--since YYYY-MM-DD]`: the flaky tests of the public CI since the newest release tag (or a day) — the warnings `lib/junit-flaky.py` left on the `rust` jobs of every `ci.yml` run, one line per test with count, platforms, first and last day (RD-1580-15). Reads only, needs `gh`. A report, never a gate: the release preflight prints it and goes on; exit 1 only when GitHub could not be asked. Test: `tests/ci-flaky.sh` |
| `advisories.sh` | Known vulnerabilities of `docker/requirements.txt` and `web/pnpm-lock.yaml`, asked of OSV; `advisories.yml` runs it weekly. Exit 1 with a finding, named with the version that fixes it, 2 without an answer; waivers with their reason in `advisories-allow.txt`, `--list` names what is asked for (RD-1480-14). Not a step of `check.sh`: the answer changes without the tree |
| `supply-chain.sh` | What GitHub's `supply-chain` job asks the release candidate, here (RD-1640-01): `cargo deny` for bans, licences, sources and advisories with the switches of `.github/actions/cargo-deny` (`tests/workflow-shape.sh` holds them equal), then `advisories.sh`. Exit 1 with a finding — number, package, fixed version —, 2 without an answer. The release chain's steps `advisories` and `advisories-again`; compiles nothing, needs the network, and its green is reused nowhere |
| `release-sbom.sh` | The release's SPDX 2.3 SBOM from `Cargo.lock`, `web/pnpm-lock.yaml` and the licence list, for `release.yml`'s `publish`; exit 1 below its floors (RD-1480-14) or with a stale licence list (RD-1490-10; `RD_SBOM_STALE_LIST=warn` for a preflight) |
| `ci-cache.sh` | CI only: `prune <repository> <ref>` deletes every Actions cache of the ref older than the newest of its family — the key without its trailing hashes and versions — so one generation stays; `ci-cache-prune.yml` runs it after CI and Soak on `main` and `development`; `stale` is the decision alone, for the test (RD-1490-02 Nr. 24) |
| `public-branches.sh` | CI only: `prune <repository>` deletes every branch of the public repository but `main` that has no open pull request, no unfinished workflow run and no push in the last six hours (`RD_BRANCH_MIN_AGE`), and every branch named after Claude at once — the public repository keeps only `main` (owner, 2026-12-07); `branch-hygiene.yml` runs it every six hours; `stale` is the decision alone, for the test |
| `ci-services.sh` | CI only: the S3 service (RustFS) for `s3-live` (`s3-start`, `s3-ready`) and clamd for `clamav-live` (`clamd-ready <container>`) (RD-1101-07) |
| `ci-package-repo.sh` | CI only, inside a client's container: `apt\|dnf\|zypper install\|refused`, the install half of `packages-repo.yml` — install, upgrade and downgrade from the fixture repository states, then an altered signed index refused (RD-180-10, one matrix since RD-1280-15) |
| `ci-tools.sh` | CI only: the checksum-pinned downloads of the `scripts` job (`linters`: shellcheck and actionlint, versions and checksums from `lib/tool-versions.sh`) and of `supply-chain` (`gitleaks`, which also runs it) (RD-1101-07), and the archivers of `clamav-live`'s two `#[ignore]` tests (`seven-zip`, RD-1480-14; `unrar`, Debian 13's non-free package unpacked into `$RUNNER_TEMP`, RD-1490-05) |
| `release-binary.sh` | CI only: release.yml's binary legs — `version-file`, `macos-helper`, `package-unix <target> <artifact>` — and the container jobs' `docker-layout <arch>:<docker arch>...` (RD-1101-07) |
| `release-candidate-run.sh` | CI only: release.yml's `candidate` job — `<owner/repo> <commit>` prints `run-id=<id>` of the green `release-candidate.yml` run on exactly that commit that still holds all five `unpacked-*` archives, or `run-id=` and the reason, and release.yml builds (RD-1520-08) |
| `release-packages.sh` | CI only: release.yml's `packages` job — `add-plugins`, `check-layout`, `install-nfpm`, `deb-rpm` (RD-1101-07), and release-candidate.yml's first two over the same five archives (RD-1520-08) |
| `release-publish.sh` | CI only: release.yml's `publish` job — `update-manifest` (the signed update manifest), `plugin-release` (the plugin release's name and text) and `app-release` (the application release's text: the points for users, then the CHANGELOG section at the tag, RD-1150-02) (RD-1101-07) |
| `release-channels.sh` | CI only: what follows a release — `newest` (the newest plain `vX.Y.Z` of origin), `package-managers`' `gate`, `push`, `winget`, `aur`, `extension-stores`' `stores-gate` — the newest tag, and only an extension that differs from the release before, its manifest's version line aside (RD-1580-05; `extension-state <commit>` prints what is compared; test: `tests/release-channels-stores.sh`) — and `container`'s `image-tags` (RD-1101-07) |
| `release-repositories.sh` | CI only: `package-repository`'s `gate`, `download`, `clone`, `sign`, `push` around `package-repo.sh` (RD-1101-07) |
| `package-linux.sh` | Linux release build → `artifacts/linux` + tarball, with `VERSION.txt` (version, commit, build time; in `release-pipeline.sh` `Release-Build X.Y.Z (Basis <sha>)` instead of `<sha>-dirty`; `profile  release` or `profile  release-test (test package, …)`); `--profile release-test` (or `RD_PACKAGE_PROFILE`) builds a test package in the faster profile, default `release` (RD-150-20); the tarball is flat and holds what release.yml's does (`lib/archive-layout.sh`), `vendor/` stays in the folder (RD-180-05) |
| `package-windows.sh` | Windows cross-build from WSL → `artifacts/windows` + zip, with `VERSION.txt`; refuses a tree without a `--full` green; `--profile release-test` and the flat archive layout as for Linux; stops when a program lacks `/DEPENDENTLOADFLAG:0x800` or imports a DLL outside the System32 inventory (`lib/pe_imports.py`, RD-1590-11; `python3 -I scripts/lib/pe_imports.py <exe>` lists a file's DLLs) |
| `package-deb-rpm.sh` | deb and rpm of one Linux architecture from its release tarball, with nfpm and `packaging/linux/nfpm.yaml.in`: `/usr/lib/rdownloader`, `/usr/bin` links, systemd user units, the menu entry and its icon (RD-1120-20), `install-kind` marker; `--render-only` writes the nfpm configurations (RD-180-05) |
| `package-msi.sh` | Per-user Windows MSI from the unpacked release zip, with WiX 5 and `packaging/msi/rdownloader.wxs`, in one of the four languages (`en` by default, `de`, `es`, `fr`, each with its `packaging/msi/<culture>.wxl`, RD-1120-20) (Windows only; `--sources-only` writes the generated plugin fragment, licence page and `wix` arguments anywhere) (RD-180-05); `--capture <unpacked agent zip>` builds the capture agent's own installer instead, from `packaging/msi/rdownloader-capture.wxs` and `capture-<culture>.wxl` (RD-1390-04) |
| `update-schema-change.sh` | `<tag> [<repo>]` prints `true` or `false` for the update manifest's `schema_change`: whether `crates/rd-db/migrations/` differs from the previous plain tag (the previous beta for a beta); `true` whenever it cannot tell; `release.yml` passes it to `update manifest build --schema-change` (RD-180-02) |
| `self-update-smoke.sh` | The self-update with real binaries (RD-180-02): `<old> <old-version> <new> <new-version>`, the old one run as a portable installation and handed three updates the way the service does (backup through the local control token, journal, `apply-update` from a copy) — the new version (exit 0, with a signed-in web and a capture event stream held open across the stop, which must neither hold it up nor need the updater's stop by force), a program that ends at once and, with `RD_SMOKE_DEBUG_BUILD=1`, one declared unhealthy (both rolled back, exit 2); Linux and Git Bash on Windows; `.github/workflows/self-update.yml` runs it |
| `released-plugins.sh` | `[X.Y.Z]`: fetch the signed plugin packages of the last release into `dist/released-plugins/`, checksums and signatures checked, for the comparison of `build-plugins.sh --list-unbumped` and `plugin-bump.sh --cascade` (RD-1740-01) |
| `build-plugins.sh` | Build, sign and package the bundled plugins → `dist/plugins`, with the packager `rd-pack` in `release-test` rather than the service in `release`; refuses changed content under a signed version; `--components-only [names]` builds and stamps for the tests, unsigned; `--list-packageable` / `--list-examples` name the bundle and the examples, which are built but not bundled (RD-150-20); the stamps, the staleness rule, the missing components and the cache key are `lib/plugin-stamp.sh`, the same-version comparison and `--list-unbumped` `lib/plugin-drift.sh` (RD-1101-04, PIPE-02); packages with `--defaults plugins/metadata.toml`, and `--completed-manifest <names>` prints the manifest a package carries, the one the comparison uses (RD-1280-18) |
| `plugin-manifest-defaults.sh` | Removes from the bundled manifests a shared field `plugins/metadata.toml` holds and a `[limits]` field at the host's default (`DEFAULT_*` in `crates/rd-plugin-host/src/lib.rs`), comments that explained only that line with it; rerunnable after a merge, `--check` names the manifests that still state one (RD-1280-18) |
| `plugin-bump.sh` | Raises plugin versions with their `CHANGES.md` sections (RD-1280-17): `--cascade` the plugins `build-plugins.sh --list-unbumped` names, `<plugin>...` the ones named; one patch number up on the manifest's first `version` line, a `## <new>` section on top of `CHANGES.md` with the maintenance sentence or `--note "<text>"`; `--dry-run` lists `<plugin> <old> -> <new>` and writes nothing; refuses a version not `X.Y.Z` or an existing section before writing anything, ends with `plugin-release-notes.sh --check` over the raised plugins |
| `host-liveness.sh` | Whether the hoster domains still exist (RD-1280-20): `match_domains` of every resolver and crawler manifest, wildcards left out, asked by `dig` and an HTTPS `HEAD` (`curl`) in parallel (`RD_LIVENESS_JOBS`, `RD_LIVENESS_TIMEOUT`); `alive`, `dead` (NXDOMAIN, no address) or `unsure` per domain; a table, or `--json`; a full run writes `docs/plugins-liveness.md`, `--out` elsewhere, `[plugin...]` narrows. Network: never in `check.sh` or CI's checks — by hand before a release, or `.github/workflows/host-liveness.yml` (`workflow_dispatch`, artifact) |
| `plugin-release-notes.sh` | The release notes of one plugin version: its `## <version>` section in `plugins/<plugin>/CHANGES.md`, as one line of plain text — a maintenance section gives way to the newest older one with content, as `In <version>: …`, or nothing (RD-1280-17); the release workflow hands it to `plugin index build --notes` (RD-160-09, RD-1140-03). `--check`: every bundled plugin and every example (`--list-examples`, RD-1190-10) has a section for its manifest's version, each at most 300 characters, English, without job numbers, paths, Rust identifiers or lists of other plugins; exit 1 while any finding is left (`check.sh`'s file checks, the preflight, the release's docs gate) |
| `release-notes.sh` | The application's release notes for users: the version's `## X.Y.Z` section in `RELEASE-NOTES.md` as `- point` lines of plain text (a beta falls back to its release); `--anchor <version>`: GitHub's anchor of the version's `CHANGELOG.md` heading. The release's `app-release` text and `rd-pack update manifest build --release-notes` read the same section (RD-1150-02). `--check`: every section one to eight points of at most 200 characters, or the maintenance sentence, English, without job numbers, paths or code; a section with a `draft` comment passes, an empty one too; `--check --version X.Y.Z` (the docs gate) also wants that version's section, finished (`check.sh`'s file checks, the preflight) |
| `release-docs.sh` | The release documents' mechanics (RD-1270-15), run before the chain and committed by hand: `X.Y.Z [--date D]` cuts `CHANGELOG.md`'s `[Unreleased]` into `## [X.Y.Z] - <date>`, ends its `### Changed` with one point "**Plugin versions.** The versions this release raises: …" (every `plugins/*/manifest.toml` version moved since the previous `vX.Y.Z` tag, grouped by version, wrapped at 100 columns) and removes the `draft` comment of the version's `RELEASE-NOTES.md` section; refuses a version cut already or an empty `[Unreleased]`. `--plugins X.Y.Z` prints that sentence alone; `--next-draft X.Y.Z` starts the next minor's empty draft section of `RELEASE-NOTES.md` (none for a beta, idempotent) — meant for the chain before its release commit |
| `release-sections.sh` | Every released section of `CHANGELOG.md` (`## [X.Y.Z]`) and `RELEASE-NOTES.md` (`## X.Y.Z`) as the file at its tag `vX.Y.Z` left it, a job path `archive-jobs.sh` rewrote read as the one it was; a difference — a merge across a release putting entries into the released section — is printed with its diff, exit 1; a version without its tag in this clone is skipped; the sections that differed before the check are pinned by digest in `lib/release-sections.py` (RD-1220-01; `check.sh`'s file checks, the preflight) |
| `release-assets.sh` | The files of a tag's two GitHub releases, for `release.yml`'s `publish` job: `split <assets> <plugins>` drops the intermediate archives, the packager, the legs' `web-dist.tar`, the unsigned `plugin-components.tar` and docker's `*.dockerbuild` record from the downloaded artifacts and moves every `.rdplug` into the plugin release `plugins-vX.Y.Z` (exit 1 when there is none); `sums <dir>...` writes one `SHA256SUMS` per release over its own files; `agent <assets>` writes the capture agent's own `rdownloader-capture-<platform>-<arch>` archive beside each application archive, before `sums` (RD-1210-03); `agent-stage <unpacked archive> <dir>` copies the same files unpacked, the stage of `package-msi.sh --capture` (RD-1390-04); `fetch-plugins <repository> <dir>` downloads the newest release's plugins for `installers.yml` |
| `check-plugin-imports.sh` | Verify a built component imports nothing outside `rdownloader:plugin` |
| `check-capture-linux-tree.sh` | Hold the resolved Linux dependency tree of `rd-capture` against the window stacks |
| `web-dist-stale.sh` | Is `web/dist` current? Exit 0 yes, 1 missing or behind a source |
| `docker.sh` | Build and run the container image (`build`, `run --port N`, `stop`) |
| `image-labels.sh` | The version and the newest migration an image is labelled with, as build arguments; CI and the release (RD-1760-04) |
| `docker-smoke.sh` | Start an image on fresh volumes and check `--version`, `/api/v1/health` and `yt-dlp`, `streamlink`, `gallery-dl` and `apprise` as the service user, and that the licence texts and `SOURCES.txt` are in it (RD-1480-12); CI and the release run it before any push (RD-140-25, RD-1120-07) |
| `docker-tools.sh` | The container image's Python tools, hash-pinned (RD-191-09): without arguments, check that `docker/requirements.txt` is the compile of `docker/requirements.in`; `--lock` compiles it with uv for every platform, `--bump` moves every tool to its newest release first; the check is one of `check.sh`'s file checks, so every run and the preflight hold it (PIPE-05) |
| `winget-supersede.sh` | `<version> [<komac log>]`: after a winget submission, closes the token account's own open pull requests in `microsoft/winget-pkgs` for an older `degoya.rDownloader` version with "Superseded by #<new>" — never another author's, a merged one or one for the same or a newer version; every failure a warning; `release-channels.yml` runs it after komac (RD-1280-03) |
| `tool-versions.sh` | The development tools' pins (RD-1280-12): without arguments, list them; `--check` holds every copy in the workflows, the composite actions, `sdk/ci/`, the Dockerfile and the documentation to its one source — Rust `rust-toolchain.toml`, wasm-tools `lib/plugin-stamp.sh`, Node's floor `web/package.json` `engines` (RD-1300-05), nextest, cargo-xwin, shellcheck and actionlint `lib/tool-versions.sh` — and fails on a copy that moved where its rule no longer finds it; `--preflight` and CI's `supply-chain` job run it |
| `set-version.sh` | Read, set or `--check` the release version: `Cargo.toml` is the source, `web/package.json`, `extension/manifest.base.json`, `web/openapi.json` (`info.version`), the SDK workflows' `RDOWNLOADER_VERSION` (`sdk/ci/*.yml`, audit K2), the SDK templates' `min_app_version` (RD-1250-01) and the lock are its copies, listed once in `lib/workspace-version.sh` (`RD_VERSION_FILES`), which `lib/verified.sh` reads to tell a version-only bump (RD-1270-09); a copy whose content does not change is not rewritten (RD-1130-01) |
| `tag-release.sh` | Annotated `vX.Y.Z` tag for the current commit; refuses a tree without a `--full` green; never pushes |
| `release.sh` | The manual variant of the chain, kept beside `release-pipeline.sh` (RD-191-09): version, checks, packages — no commit, no tag; a release is cut with the pipeline |
| `release-pipeline.sh` | The same chain run to the tag, with an evidence log that gates it: release commit and merge, then the local check beside the candidate on GitHub (`lib/release-lanes.sh`), tag, every commit of the public side, and one push step with one list (`lib/release-refs.sh`, RD-1620-21); ends with the checkout back on `development` (RD-160-06); the evidence machinery is `lib/release-evidence.sh`, the steps `lib/release-steps-build.sh` (preflight, advisories, compat, version-bump, the local check, the packages) and `lib/release-steps-publish.sh` (doc-facts … merge-main, public-ci, evidence-gate, tag, prepare-public) (RD-1101-04); with `--push` alone `build-linux`, `build-windows`, `verify-artifacts` and `smoke` are release-candidate.yml's on GitHub, dispatched by `public-ci`, and `tag` needs its green of exactly the tagged tree; `--push --local` runs them here (RD-1520-07) |
| `release-start.sh` | Start web build → `release-pipeline.sh <version> [--push [--local]]` detached (a version is `X.Y.Z` or `X.Y.Z-beta.N`) (`setsid nohup`); log, PID and exit code under `/tmp/claude-<uid>/release-<version>/` (RD-140-06), exit 75 when the chain waits for the pushes; first refuses, compiling nothing and naming each fix, baselines behind the version, a dirty tree and missing release documents (`release-docs.sh --check X.Y.Z`, the docs gate's own check, RD-1300-04) |
| `prune-target.sh` | Keep `target/` small: per `deps` directory keep the newest hash variant per stem and artifact kind — a build's `.rlib`, a `check`'s `.rmeta` or `.d`, a test binary each count on their own (`--keep N`, RD-160-06), in Cargo's build-dir layout (`<profile>/build/<package>/<hash>/`) the newest unit directory per package, fingerprinted unit and output kind (RD-1460-01), drop stale unhashed split debug info and every `incremental/`; never `target/wasm32-unknown-unknown/`; `--dry-run` says what would go, lock-free; `--if-free` prunes only what no build holds right now and never waits (RD-160-06), and every exit other than 0 names its reason — the failing command and line, and the target given up on (RD-1270-13); the lanes under `target/lanes/` each under their own lock, and with `--all` every worktree's own target (RD-140-06) |
| `release-smoke.sh` | Start the built binary and check the real API and UI |
| `e2e.sh` | End to end against a fresh service (RD-180-12): the Chrome extension in Playwright's Chromium, paired through its options page, sending a page from its popup (needs `127.0.0.1:8710` free), the web interface in Chromium with axe in both colour modes (RD-1480-25; the interface the binary embeds), the extension in Firefox where `firefox` and `geckodriver` are installed, otherwise named as not run (RD-1480-04), and the capture agent's `configure`, `run`, `rdownloader://` and Click'n'Load handover, each asserted in the LinkGrabber; `--browser`, `--capture`, `--bin-dir DIR` (default: the newest pair of `release-test`, `release`, `artifacts/linux`), `--build` (`release-test`, its cargo call at `-j $JOBS` under the lock and lane every heavy script takes, as `--build-only`); lock-free otherwise; the autostart step runs only in CI's `e2e.yml` (`docs/development.md#end-to-end-runs`) |
| `soak.sh` | A long run of a built binary (`--binary`, else `artifacts/linux/`, else `target/release/`; builds nothing) from a throwaway data directory under `--out` (default `artifacts/soak/<time>/`) against a local HTTP fixture with ranges that cuts every transfer off every two minutes: keeps a queue going, verifies every completed file byte for byte, samples memory, open files, threads, database size and throughput and fails naming each budget of `soak-budgets.toml` it exceeded (`[budgets.<platform>]` overrides one on that platform, the verdict names it); `--duration` (default 5m, at least 3m for the growth windows); `samples.csv`, `summary.json`, `server.log`; the nightly `.github/workflows/soak.yml` runs it for 2 h; `lib/soak.py evaluate [--platform windows]` judges a samples file again (RD-180-12, RD-1101-02) |
| `export-public.sh` | Export a release tag to the public repository as one fresh commit, minus `public-exclude.txt` (all of `docs/` among it), refusing a link from what stays into what is left out, after a gitleaks scan; pushes only with `--push` (`--branch <name>` for an unreleased export, `--skip-push-ci` to keep its push from starting CI, `--candidate` for the release candidate: the commit the release will be, RD-1520-08) |
| `export-wiki.sh` | Convert the private user wiki to GitHub-wiki form and commit it as "Handbook for <version>" into the public wiki's clone; pushes only with `--push`. Leaves out a page whose first line is `<!-- private page -->` (and its sidebar entry) and every section between `<!-- private -->` and `<!-- /private -->` lines; refuses a public link to either, a link into a path `public-exclude.txt` names, an unbalanced marker and marker text anywhere else |
| `update-website.sh` | Set the website's `app/data/release.json` (`~/projects/rdownloader-website`) to a release — version, today's date; tag, asset, image and wiki links derive from it — check its wiki links against the public wiki clone, run its tests and `pnpm run generate`, look for the version on the download page of every language, commit "Release <version>" on its `main`; pushes only with `--push`. Never deploys: the last line names the built `.output/public/`, which the owner uploads by hand |
| `release-push-targets.sh` | `<version>`: asks every remote a release is pushed to — GitLab, the GitHub repository, its wiki, the website — whether it answers and would take the push (RD-1650-02): `git ls-remote`, then `git push --dry-run`, so nothing is pushed; every finding is named, exit 1. A branch behind its remote and a tag it already has count; the rules of a protected branch cannot be seen this way. git's own credential helper answers, the script reads and prints no credential. `release-start.sh --push` runs it before the web build, `release-pipeline.sh --push` as its first step |
| `release-branches.sh` | The wiki's and the website's release branches (RD-1270-16): `new X.Y` makes the worktrees `<checkout>-X.Y` on `release-X.Y` from the local `main` (an existing branch gets its missing worktree, one already checked out is left), `ff X.Y` moves `main` to `release-X.Y` by fast-forward only — refused with its reason, before either repository moves, when `main` has commits the branch lacks or a worktree involved is dirty — and `status X.Y [--quiet]` exits 1 when a release branch is ahead of `main`, which `release-start.sh` prints as a warning; `RD_WIKI_SRC`, `RD_WEBSITE_DIR`; nothing fetched or pushed |
| `screenshots/shots.sh` | The screenshot tool (RD-1270-16): a demo service on its own port and data directory (`RD_SHOTS_WORK`, default `/var/tmp/rdownloader-shots-<uid>`) with synthetic data (`seed.mjs`, the mock origin `mock.py` and on `RD_SHOTS_NNTP_PORT` its news server `nntp_mock.py` — SOCKS5 and NNTP on one port, yEnc articles with their CRC, each connection throttled — for the `usenet` group, `seed.mjs usenet-on`/`usenet-off`; through the mock's proxy `remote_mock.py`, Real-Debrid's API over TLS behind a `CONNECT` with a certificate of a throwaway CA `openssl` makes at the mock's start in `<work>/tls/` — never committed, discarded by `fresh` — which `seed.mjs remote` trusts through the custom CA setting before it adds a demo account and five jobs for `16-remote-jobs`, RD-1490-13), the views of `views.mjs` taken by group — each view named as the wiki's `NN-*.png`, a new one numbered when it is added — and delivered by `deliver.py` to the targets of `targets.json`: the wiki's `images/screenshots/` (PNG 1440x900, dark, English), the website's `public/screenshots/` (WebP at device scale 2) and `.github/readme/downloads.png`, sizes checked before anything is written; steps `fresh start seed capture deliver stop` or `all` (a failed step skips the ones after it, a later `stop` still runs after the run's own `start`), `--pkg DIR`, `--views 05,19-logs` (only the views that changed), `--version`, `--line X.Y` for the release worktrees; `alts.py` writes the wiki's alt texts from `alts.json`, which name no numbers (`--lint`); the images it does not take are `by_hand` in `targets.json` with their reason |
| `api-contract.sh` | Regenerate `web/openapi.json` and the TS types (`--check` to verify) |
| `web-declarations.sh` | Regenerate `web/components.d.ts` and `web/auto-imports.d.ts` with a vite build into a directory of its own, never `web/dist`; among `integrate.sh`'s generators, because a worktree's `--full` builds no frontend. `--check` builds nothing: every component has its line; `check.sh`'s web half runs it |
| `build-extension.sh` | Lint (oxlint over `extension/src`, `--deny-warnings`, needs `web/node_modules`; RD-1560-37), test, build and verify Chrome/Firefox → `artifacts/browser-extensions` (`--skip-tests`, `--test-only`) |
| `generate-icons.sh` | After `web/public/favicon.svg` changed: the extension PNGs (16–128 px), the web app's install icons (192 and 512 px, also the deb/rpm menu entry) and `resources/rdownloader.ico`, rasterised with `sharp` through `npx` (needs network on the first run) and assembled into the `.ico` with ImageMagick's `magick`; the results are committed (RD-090-08, RD-1120-20) |
| `firefox-amo.sh` | `lint <dir>`: AMO's validator (`web-ext lint`, pinned) on the Firefox build, in CI (RD-160-07); `submit <dir>`: uploads it to the AMO listing for review (`--channel listed`, the review not waited for), nothing when AMO has that version already; credentials only from `AMO_JWT_ISSUER`/`AMO_JWT_SECRET`, without them or when AMO refuses a warning and exit 0 (RD-170-10) |
| `chrome-webstore.sh` | `upload <zip>`: the Chrome build as the Web Store item's draft; `publish <zip>`: uploaded and submitted for review — Web Store API v2, nothing when the store has that version already; credentials only from `CWS_CLIENT_ID`/`CWS_CLIENT_SECRET`/`CWS_REFRESH_TOKEN` and `CWS_PUBLISHER_ID`, none of them in a command line, without them or when the store refuses a warning and exit 0 (RD-170-10) |
| `edge-addons.sh` | `upload <zip>`: the Chrome build as the Edge Add-ons product's draft; `publish <zip>`: uploaded and submitted for certification — Edge Add-ons API v1.1, a version the store has already ends in nothing to do, an operation answered HTTP 202 is waited for like `InProgress` (RD-1120-07); credentials only from `EDGE_CLIENT_ID`/`EDGE_API_KEY` and `EDGE_PRODUCT_ID`, none of them in a command line, without them or when the store refuses a warning and exit 0 (RD-190-11) |
| `package-managers.sh` | `<version> <SHA256SUMS> <outdir>`: the Homebrew formula and the Scoop manifest of a release from `packaging/homebrew/rdownloader.rb.in` and `packaging/scoop/rdownloader.json.in`, and the tap's and the bucket's README from the `README.md.in` beside each, with every archive's SHA-256 from the release's `SHA256SUMS`; `--repository OWNER/NAME` (tap and bucket are `<owner>/homebrew-rdownloader`, `<owner>/scoop-rdownloader`), `--base-url` for a local fixture; the winget manifests (`<outdir>/winget/`, RD-180-07) and the AUR repository (`<outdir>/aur/`: `PKGBUILD`, `.SRCINFO` from `SRCINFO.in`, the systemd user units; `pkgver` with `-` as `_`, RD-180-08, today RD-190-10) from `packaging/winget/` and `packaging/aur/`; the release workflow pushes or submits the result, `ci.yml` and `package-channels.yml` install it (RD-180-06); `--check-aur <outdir>` refuses a rendered `PKGBUILD` with the maintainer placeholder or none, run before the AUR push (RD-190-10) |
| `package-repo.sh` | `<incoming> <site>`: files a release's `.deb` and `.rpm` packages into the apt and dnf repository tree `<site>` (pool, per-architecture `Packages`, `Release`/`InRelease`/`Release.gpg`; rpms signed with `rpmsign`, `createrepo_c` metadata with `repomd.xml.asc`), keeps the newest `--keep` (2) versions per package and architecture, and renders `rdownloader.sources`, `rdownloader.repo`, the public key and the README from `packaging/repository/`; signs with the only secret key in `$GNUPGHOME` or `--key`; `--base-url` for the address, `--refresh` to sign again; the release workflow pushes the result to `<owner>/rdownloader-packages`, `packages-repo.yml` installs from it (RD-180-10) |
| `release-build-env.sh` | `--target TRIPLE [--release-tag vX.Y.Z] [--source DIR] [--cargo-home DIR]`: the environment a release binary is built in, as `KEY=VALUE` lines for `$GITHUB_ENV` — `SOURCE_DATE_EPOCH`, `RD_VERSION`, `RD_BUILD_TIME` and `RD_BUILD_COMMIT` from the commit (with `--release-tag` through `rd_build_stamp`: `Release-Build X.Y.Z (Basis <sha>)`, refused when the tag is not `Cargo.toml`'s version), and for a Linux target the checkout, cargo and rustup homes remapped through `CARGO_TARGET_<TRIPLE>_RUSTFLAGS` and `CFLAGS_<triple>`, never `RUSTFLAGS`; release.yml's binary jobs and repro.yml's rebuilds both run it (RD-180-12, `docs/reproducible-builds.md`) |
| `worktree.sh` | Create, check and finish a feature worktree without the symlink traps; `new --own-target` gives it a check lane of its own (RD-140-06) |
| `i18n-key.sh` | Add one translation key to every required catalogue at once, languages named (`de=… en=…`) or positional; a French value gets its no-break spaces and apostrophes (`lib/fr_typography.py`, also run by hand after a merge) |
| `migration-pin.sh` | Pin a new migration's checksum in `crates/rd-db/migrations.sha384` (appends only) |
| `migration-baselines.sh` | `<X.Y.Z>`: moves the migration-forward suite's ratchet to a release before `release-start.sh` — its row in `BASELINES` (the tag's highest migration, else the tree's), the row older than the two newest minor versions dropped with its `every_release_baseline!` test, per-migration tests left behind named; a pre-release keeps the baselines; `--check` exits 1 when the files are not at that release (RD-1280-23) |
| `mcp-coverage.sh` | Regenerate the MCP capability comparison in `crates/rd-api/mcp-coverage.md` (`--check` to verify) |
| `licenses.sh` | Regenerate the dependency licence list of the About page, `crates/rd-api/licenses/third-party.json`, and the texts in full every package carries, `THIRD-PARTY-NOTICES.txt` beside it (`lib/third_party_notices.py`, RD-1480-12), after `Cargo.lock`, `web/pnpm-lock.yaml` or `rust-toolchain.toml` changed (`--check` to verify); the Rust part is `cargo tree` per shipped target, so it lists what a package contains; refuses a licence outside deny.toml's `allow` (`lib/licence_policy.py`); needs `pnpm install` in `web/` and the toolchain's `rust-docs`, and asks the npm registry only for a package of another platform the list does not record yet. The texts come from cargo's registry, `web/node_modules` and the toolchain, never from the network |
| `archive-jobs.sh` | Move finished job files (`Implemented`, `Blocked/No-Go`, working files of tagged releases) into the jobs archive, rewrite every link and path to them, move their index rows and recount (RD-140-19); with nothing due it only recounts a Job Inventory the catalogs contradict and writes the index's status words from the job files (RD-1480-24; `--check` names a word that differs without failing); `--check` names what is due, any open job lying in `archive/`, any row listed twice or in the index of the other directory (a run mends those the job files decide, RD-1220-01: `lib/archive_jobs_rows.py`), any miscounted inventory row, any status line that is missing or not one of the five words (RD-191-09) and any counted status line (`gezählt: <n> offen, <m> abgehakt`, RD-1270-17: `lib/archive_jobs_counts.py`) its file's checkboxes contradict, which a plain run rewrites, every open box `- [ ]` of `archive/` whose paragraph (box line and indented lines) carries no `→ offen in RD-<id>` and whose text is not struck `~~…~~` (`file:line: text`; `Blocked/No-Go` files exempt, working files without a status not) and every such mark naming no job file (RD-1490-01: `lib/archive_jobs_refs.py`), and exits 1 (`--due-ok`: what is due is only named — the release chain's form before its `archive-jobs` step, `RD_RELEASE_VERSION`) — `check.sh` runs it on every change (RD-140-24); refuses uncommitted changes in the jobs directory; the rules are `lib/archive-jobs.py` with `lib/archive_jobs_status.py` (status words, what is due) and `lib/archive_jobs_links.py` (the link rewrite) (RD-1101-04) |
| `job-evidence.sh` | Close a wave's jobs after the merge into `development` (RD-1270-14): `job-evidence.sh <integration-logdir> <job-id>[=<note>]...` sets the status `Implemented`, appends the evidence line ("— Nachweis der Welle …": the Summary counts of `check.log`, the `--windows` green from `status`, the GitHub greens covering the tree from `.git/rd-verified-ci` with the run id from `public-ci.log`, the generators' commit; the note names the job's tests), marks every open box "→ offen in RD-1120-24" and copies it word for word into a `### Aus RD-…` section there with a link into the archive; a `--full` a recorded green covered whole or in one half names that green's tree in place of the counts it did not run, and a `check.log` short of its green commit, its `--full` green or a Summary line is refused with that reason (RD-1410-02); refuses (exit 1, nothing written) a red or unfinished run and a tree without a Windows green on GitHub and a Linux green, GitHub's or the local `--full` green of the Rust half (RD-1280-14); idempotent, also after `archive-jobs.sh`; boxes the run proves are ticked by hand before it, `archive-jobs.sh` after its commit |
| `doc-facts.sh` | Write the release facts the documentation repeats — feature-list date and version, bundled-plugin count, MCP tool count, `rdownloader:plugin@X.Y.Z` — from their sources; `--check` writes nothing and exits 1 on a stale value, 2 on a reworded anchor; `--wiki DIR` includes the user wiki, `--wiki-only DIR` writes or checks the wiki alone with the facts read from this checkout (RD-1270-16), `--version X.Y.Z` with it for the release the wiki is written for; the wiki's Synology page names the stable version as its image tag (RD-1650-23); the pipeline's `doc-facts` step and `docs-gate` run it (RD-140-24) |
| `wit-reference.sh` | Generate the plugin contract reference — every world, interface, function, record, variant and enum of `crates/rd-plugin-api/wit/rdownloader.wit` with its doc comments — into the user wiki's `plugins/plugin-reference.md` between `<!-- BEGIN wit-reference -->` and `<!-- END wit-reference -->` (`--wiki DIR`; with `--check` writes nothing and exits 1 when stale), and the newest supported `api_version` into the page's examples and its sentence on the supported version (RD-1650-23); `--print` writes it to stdout; `--check` alone reads the WIT strictly and exits 2 on a construct it does not know — CI runs that; job-id and ADR parentheses of the WIT's comments stay out of the page, a job id elsewhere in one is exit 2; the pipeline's `docs-gate` runs `--wiki --check` (RD-160-04) |
| `check-sdk-templates.sh` | Every world of the WIT has a template in `sdk/templates/<world>` building that world, with a manifest, the current contract copy, a `README.md` and a unit test, and no template lacks a world; every template on the workspace's `wit-bindgen`, an `api_version` the core accepts and the `min_app_version` that first accepts it, the templates' `min_app_version` and the `sdk/ci/` pin at the workspace version, the first release of the contract a floor once tagged (audit K2, K4, RD-1250-01); CI's `components` job runs it (RD-160-04) |
| `check-actions-pinned.sh` | Every `uses:` in `.github/workflows/`, `.github/actions/` and the SDK's `sdk/ci/` names a full 40-hex commit (`owner/repo@<sha> # vX.Y.Z`); local `./` actions pass, a `docker://` image only by digest; files as arguments check those instead; `check.sh` runs it every time (1.8) |
| `actions-outdated.sh` | Which of those pins are behind the newest release of their major, or not the commit of the tag their comment names (annotated tags followed); a branch pin (`# stable (branch; …)`) against the branch's head; a newer major as a `major:` line for the owner's list. Asks the GitHub API, read only (`GH_TOKEN` in the header only, if set); exit 1 a pin behind or mismatched, 3 a query not answered, a rate limit included. Reaches the network, so no check runs it: the release skill, step 1 (RD-1600-04) |
| `compat-check.sh` | The breaking-change gate of the public contracts: `web/openapi.json`, the plugin WIT and the names clients hold on to (error codes, event names, webhook fields and headers, MCP tools) against the highest `vX.Y.Z` tag not above the workspace version (`--base <ref>` for another); one line per break (`BREAK rest:path-removed:/api/v1/…`), exit 1 unless `compat-breaks.toml` acknowledges it for a later release or, for the WIT, the package version moved a major (before 1.0: a minor) step; the pipeline's `compat` step and CI's supply-chain job run it (RD-170-08); the rules are `lib/compat-check.py` with its REST half `lib/compat_rest.py` and its WIT half `lib/compat_wit.py` (RD-1101-04); the names are read from the sources at both refs by `lib/compat_names.py` (RD-1480-10), which exits 2 when a list can no longer be read where it was |
| `sign-tools-manifest.sh` | Re-signs the embedded tool manifest: changes from a JSON file, `--set <name>:<platform> field=value…` or `--bump` alone, `sequence` + 1, `issued_at` today; refuses on a dead download (`tools-manifest-check.sh`) or a missing key with the file untouched; finds the tool-manifest key itself (`RDOWNLOADER_TOOLS_KEY`); signs with `rd-pack tools sign-manifest` in `release-test` under the build lock and shows the payload's diff (RD-1110-14) |
| `tools-manifest-check.sh` | Every download the embedded tool manifest names (or `<manifest.json>`, signed or a bare payload) answers a HEAD request with the size the manifest declares; one URL shared by two entries is asked once; `--list` prints `url<TAB>size` without the network; `.github/workflows/tools-manifest.yml` runs it weekly and on a change of the manifest (RD-1101-13) |
| `owner-site-rules.sh` | Private repository only, left out of the public export with `private/`: writes the owner's own site rules (`private/site-rules/owner-rules.json`, `RD_OWNER_SITE_RULES`) as an unsigned export file the settings page imports, `artifacts/site-rules/rdownloader-site-rules-<version>.json`; `--out <dir>` writes elsewhere, `--check` only checks the shape, unique kebab-case ids and required fields. The `release` skill runs it at every release (RD-1230-03) |
| `session-state.sh` | Print the repository's state for a new session: worktrees ahead/behind `development` and dirty, the last greens, running chains under `/tmp/claude-<uid>/*/pid`, tags against `origin`, open GitHub runs; `--brief` for a session's first look, `--no-network` skips the remote parts (RD-140-26) |

### `check.sh`'s modes

| Mode | What it runs | What it records | Who runs it |
| --- | --- | --- | --- |
| *(none)* | Branch level (RD-120-58): clippy and tests of the touched crates, lib/bin tests of one level of reverse dependencies, whose test programs are only compiled (RD-1720-01), `rd-api --lib`, the `rd-api` suites `lib/rd-api-tests.map` selects; web and extension when touched | a branch green for HEAD (`.rd-verified/`) | one per branch, at its end; never on an integration branch |
| `--full` | Everything: workspace, every `rd-api` suite, crash matrix, web, extension; clippy only over what changed since the closest recorded `clippy` green (a member's own targets for its test code, the reverse hull of a changed library; none when that reaches rd-api or a manifest), recorded as `clippy` for the tree (RD-1410-04); out of reach, the whole workspace as `--clippy-all` lints it when `Cargo.lock` or a manifest changed since the newest `clippy` green, otherwise a skip named again above the closing line (RD-1590-09); ends before the lock when a `--full` green covers the content up to documentation (RD-160-06), per crate when one covers it in part (RD-1150-06); over a tree a preflight green covers it also skips the file checks, `cargo fmt`, both maps and gitleaks, while job layout and version copies still run (RD-1280-13) | each half (`rust`, `web`, `clippy`, `preflight`) by tree in `.rd-verified-full/`, a red run the green halves too (RD-1270-22) | once per wave on `development` / the integration branch, the release chain |
| `--again` | With `--full`, `--windows` or `--preflight`: runs even what a green already covers | as the mode it goes with | after a suspected bad record |
| `--defer` | `git diff --check`, locale parity and the typecheck as the diff demands; only text, translations and appearance, anything else refused by name | nothing — the next ordinary run takes the commits along | a triviality |
| `--preflight` | Everything that compiles nothing (RD-1110-15, `lib/preflight.sh`), no lock, every finding collected; only the file checks over a tree a preflight green covers (RD-1270-13) | the half `preflight` by tree | wave agents before their report, `integrate.sh` after the merges, the release chain |
| `--rust` | The Rust half alone | as the run's level | narrowing by hand |
| `--web` | The web half alone (Vitest, `typecheck:full`, extension) | as the run's level | narrowing by hand |
| `--clippy <crates>` | Clippy over the named crates | nothing | linting by hand |
| `--clippy-all` | Clippy over the whole workspace at `JOBS=2` | nothing | deliberate; it has taken WSL into swap |
| `--windows` | The Windows lint alone: `cargo xwin clippy` over every crate, all targets and features, in `target/lanes/windows-lint` (RD-140-23) | the half `windows` by tree | `integrate.sh` before `--full` |
| `--gate` | `integrate.sh`'s gate: whole-workspace clippy for Linux and the Windows lint side by side, both `--keep-going` (RD-1100-13); `RD_GATE_SERIAL=1` one after the other | each half's green by tree | `integrate.sh` |

Every mode shares the rest:

- **A failing stage does not end the run.** Every failure, with its failing tests or compiler
  errors, is listed at the end and in `$RD_CHECK_LOGS/failures` (default
  `/tmp/claude-<uid>/check-<checkout>`; `lib/stages.sh`, RD-1100-13).
- **The web half runs beside the Rust half** when it builds no `web/dist`, Vitest with
  `RD_VITEST_WORKERS` workers; `RD_WEB_SERIAL=1` runs it after (RD-1270-13, RD-1270-23).
- **A half counts as covered** when only what it does not read changed (`lib/check-reuse.sh`,
  `lib/inert-paths.sh`, RD-1120-06). A manifest, `Cargo.lock`, the toolchain, a build script,
  `rd-core` or a migration runs the whole half (`lib/check-reuse-crates.sh`, `lib/crate-graph.sh`).
- **A run that compiles refuses** a worktree with a `web/dist` of its own in the main target
  (`lib/web-dist.sh`), and builds stale or missing components itself (RD-1100-13).

The Cargo-heavy scripts take their parallelism from `scripts/lib/jobs.sh` (RD-130-17), the one
place the defaults live. `JOBS=<n>` sets cargo's build jobs — memory, since each job is a
`rustc` or a link; the default is 4. `TEST_THREADS=<n>` sets nextest's `--test-threads` in
`check.sh` — CPU only, since building is over by then — and defaults to twice `JOBS`, capped at
the machine's core count (RD-140-06). `RD_VITEST_WORKERS=<n>` sets Vitest's `--maxWorkers` while
`check.sh` runs the web half beside the Rust half — the cores `TEST_THREADS` leaves, at most
`TEST_THREADS`, at least 2 (8 on 32 cores); alone (`--web`, a skipped Rust half, `RD_WEB_SERIAL=1`)
and in CI Vitest keeps its own default, the cores less one (RD-1270-23). All three must be positive
whole numbers; anything else stops the script before cargo sees it.

**sccache, where it is installed.** Every script that takes the lock puts `sccache` in front of
rustc (`RUSTC_WRAPPER`) when `command -v sccache` finds it, with `CARGO_INCREMENTAL=0` — sccache
does not cache incremental output — and `SCCACHE_CACHE_SIZE` (default `40G`) as its ceiling. The
checkout stamp keeps its job: it makes cargo ask rustc again for this checkout's crates, and sccache
answers an unchanged file from the cache. A `RUSTC_WRAPPER` you set yourself is left alone;
`RD_NO_SCCACHE=1` switches it off. Nothing installs sccache.

**Build speed on GitHub (RD-150-10, RD-1100-13).** `ci.yml`'s `rust` job keeps its dependencies
in `Swatinem/rust-cache` and links with mold on Linux and `rust-lld.exe` on Windows. No workflow
runs sccache any more (it hit 0-24 % and held 1.9 GB of the repository's 10 GB), and every Rust
cache is saved from `main` (or `development`) only and restored everywhere else — a `ci/*`
branch's own cache served that branch alone; when a release push to `main` skips the tests,
`warm-cache` builds what `rust` builds without running it and saves (`docs/architecture.md#build`
has the sizes). The `components` job and the release's `plugins` job restore the
plugin components from `actions/cache` under the key `scripts/build-plugins.sh --cache-key`
prints, then build only what their stamps call stale or missing; the release still signs every
package. In the release, `binaries` compiles without waiting for `plugins`, a small `packages`
job lays the signed plugins into the archives, and the macOS Intel binary is cross-compiled on
the Apple Silicon runner. Locally, Linux links with rust-lld, Rust's default since 1.90; mold is
a per-machine choice in `~/.cargo/config.toml` (`docs/development.md`), because a repository
config cannot say "only where it is installed".

**The heavy scripts serialise themselves.** `check.sh`, `build-plugins.sh`, `package-linux.sh`,
`package-windows.sh`, `release.sh`, `release-pipeline.sh`, `api-contract.sh`, `prune-target.sh` and `sign-tools-manifest.sh` (unless `RD_PACK` names a built packager) re-run themselves
under `flock` on `/tmp/rd-build.lock` through `scripts/lib/lock.sh`, so "check whether another
build is running" is no longer anybody's job. A chain such as `release.sh` holds exactly one lock;
the nested calls see `RD_LOCK_HELD=1` and pass straight through. `RD_LOCK_FILE` picks another
lock, `RD_LOCK_WAIT` changes the two-hour ceiling (giving up exits 199 and says so, rather than
failing silently). Once it holds the lock a run also waits while `MemAvailable` in
`/proc/meminfo` is below `RD_MIN_FREE_MB` (default 6144; `0` switches the gate off), reporting
every 30 s and giving up with exit 198 after `RD_LOCK_WAIT` — the lock keeps these scripts
apart, the gate holds a run back against load from anywhere else. And `RD_NO_LOCK=1` runs without a lock at all — which also makes the `target/`
stamp in `check.sh` your own responsibility, because that marker only stamps on a checkout change
and it is the lock that stops two checkouts interleaving. Deliberately lock-free: the pure
queries `build-plugins.sh --list-stale`, `--list-missing`, `--list-unbumped`,
`--list-packageable` and `--source-hash`, `set-version.sh`, `worktree.sh check`, `release-pipeline.sh --plan`, `prune-target.sh --dry-run`, and
`check.sh --defer`, which runs no cargo, and `check.sh --preflight`, which builds nothing.

**Lanes (RD-140-06).** A run takes two locks: first the one of the target directory it builds
in — `/tmp/rd-build.lock` for the main checkout's shared `target/`, so a checkout still on the
single-lock scripts of 1.3 waits for it too, and `/tmp/rd-build.lock.target-<checksum>` for any
other — then the first free of `RD_LANES` lanes (default 3). Since RD-1580-23 a lane is one of
the machine's build slots, which every project that builds here shares: `/tmp/rc-build.lock`,
`/tmp/rc-build-2.lock`, `/tmp/rc-build-3.lock`, looked for every second. Taking one is
`scripts/lib/build-slots.sh` — rCommander's `scripts/lib/lock.sh` of RC-120-58 (commit
`8bc3a3d8f`) unchanged, with its test as `scripts/tests/build-slots.sh`; `scripts/tests/lock-lanes.sh`
holds the file's checksum, so a change to it is a decision and not a drift. Everything that shares `target/` therefore still runs
one at a time, as the checkout stamp needs; a second lane is a target directory of its own:
a worktree made with `scripts/worktree.sh new --own-target <branch>` (`<worktree>/target`, its
`wasm32-unknown-unknown/` a link to the shared components, the flag in its git directory so it
goes with the worktree) or the release chain's Windows package (`target/lanes/windows`). A fresh
target is claimed without stamping. Three slots, `JOBS=12` and clippy at 4 are the owner's
decision of 2026-12-14, after a measurement on rCommander's workspace (a cold
build holds 5 to 6 GiB; 8 and 16 jobs take the same time); `RD_MIN_FREE_MB` is checked per lane
when it starts.
Opt-in, because one lane's debug working set is ~52 GiB and a wave has up to ten worktrees
whose agents do not compile (measurement: the job file of RD-140-06). A linked worktree finds its
target without `CARGO_TARGET_DIR` now (`scripts/lib/lanes.sh`); a value that is set still wins.
Every lock is held with `flock -o`, so nothing a run starts — the sccache server above all —
inherits the lock and holds it after the run. `RD_LOCK_NO_SLOT=1` takes the target's lock only,
for `prune-target.sh`, which compiles nothing.

**Do not wrap a locking script in `flock` yourself — it deadlocks.** `rd_take_lock` re-executes
the script under `flock`, so `flock /tmp/rd-build.lock bash -c '… scripts/build-plugins.sh …'`
leaves the inner call waiting for a lock its own parent holds, up to `RD_LOCK_WAIT` (7200 s).
`RD_LOCK_HELD` prevents nesting *within* the family; it cannot see a wrapper that set no such
variable. The symptom is indistinguishable from a hung job — the lock is held and nothing is
compiling — so the diagnosis is worth writing down: `fuser -v /tmp/rd-build.lock /tmp/rd-build.lock.* /tmp/rc-build*.lock` names the
holders, and **two `flock` processes on the same file** is the signature. Wrap only bare `cargo`
and `pnpm` commands; the scripts need no help.

## What a run checks, and what it does not

**Two levels (RD-120-58).** Without `--full`, `check.sh` runs at **branch level**. It derives the
change set once — everything since the OLDER of the branch point and the last green run of this
checkout — and runs what that demands: clippy (all targets) and every test of the touched crates
under `crates/`; the library and binary tests of **one level** of reverse dependencies, whose
test programs are compiled by Clippy and not run (RD-1720-01; not `rd-api`'s six, which the map
decides, nor crash programs, empty without their feature); `rd-api --lib`; and only the `rd-api` integration suites the change needs. A suite is one module of the
six integration binaries, one per subject (`crates/rd-api/tests/<subject>/main.rs`, RD-150-10);
the run builds the binaries holding the selected suites, in batches of four, and with nextest
filters them to those suites (`-E 'test(/^(mfa|auth)::/)'`). Which suites is
`scripts/lib/rd-api-tests.map`: a changed suite file selects itself, a binary's `main.rs` its
suites, a row per source area selects the suites whose routes that area serves, and a path under
`crates/rd-api/`, one of its crates `crates/rd-api-*/` (RD-160-06), `crates/rd-core/` or a
migration that no row matches selects **all of them** — where the mapping is not clear the answer
is the wide one. The run refuses a map row naming a
missing suite, a suite no row names, a suite file its `main.rs` does not declare and a test file
directly under `crates/rd-api/tests/`, so a new suite needs its `mod` line and its row. The crash matrix, web and extension
keep their triggers: the matrix for every crate that owns a crash point (the list in `check.sh`),
`failpoint.rs` or `crates/rd-core/recovery-matrix.md`; web and
extension for `web/` and `extension/`. A change to the toolchain, nextest or deny config runs the workspace
and every `rd-api` batch. A change to the root `Cargo.toml` or `Cargo.lock` does so only when
`lib/lock-scope.py` cannot narrow it (a profile, a member, `[patch]`, anything outside
`[workspace.dependencies]`); otherwise the members whose resolved tree changed count as touched,
and the run names them with the reason (RD-130-17). `tests/lock-scope.sh` holds those rules
against fixtures.

**The scripts check themselves** (RD-140-22). When anything under `scripts/` but its
documentation, another tracked shell script or anything under `.github/` (RD-1101-07: two tests
read the workflows) changes, and under `--full`, `check.sh` runs `bash
-n` and `shellcheck --severity=warning` over every tracked shell script outside the test fixtures,
the shipped ones in `packaging/`, `docker/` and `resources/` included (settings in `scripts/.shellcheckrc`; without
`shellcheck` installed it says so and skips it — `uv tool install shellcheck-py` provides one),
then every `scripts/tests/*.sh`, four at a time (`RD_SCRIPT_TEST_LANES`, RD-1650-02), and after
them, one by one, those `lib/script-tests-alone.list` names with the reason: they take locks or
judge time. Each lint command and each test is a stage of its own with its own log
(RD-1110-15): a red one is recorded in `failures` and the run goes on — until 1.11 the
first red test ended a `--full` run before the Rust and web stages. They need no build and take
seconds together: the Cargo.lock
scope rules, the exports' link guard, the job archive, the scope boundary, and `worktree.sh`,
`i18n-key.sh`, `migration-pin.sh`, `migration-baselines.sh`, `set-version.sh`, the release pipeline's evidence gate and
`run_step`, `export-wiki.sh`'s private markers, `integrate.sh`'s merge half, merge drivers, gate
and run order (with stand-ins for what compiles), `public-ci.sh` with its job-level reporting and
`ci-log.sh` against scratch repositories and a stub `gh`, `check.sh`'s failure list and its
collecting script tests (`check-stages.sh`), its preflight (`check-preflight.sh`), its gate (`check-gate.sh`), the reverse dependencies' test programs it compiles (`check-dependant-tests.sh`), its web half beside the Rust half
(`check-web-beside.sh`), the halves a red `--full` records and the next reuses (`check-record.sh`), the `--full` lint from the gate's `clippy` green to the release's `step_clippy` (`release-clippy-reuse.sh`) and its workspace lint after a dependency change (`full-lint-dependencies.sh`), the parallelism defaults of `lib/jobs.sh` (`jobs.sh`) on a stand-in `nproc` and `watch-run.sh` against stand-in runs, the `rd-api` suite selection
(`rd-api-suites.sh`) on a scratch tree, the documentation's release facts
(`doc-facts.sh`) on a fixture tree, the contract reference and the template check
(`wit-reference.sh`) on a fixture contract, the breaking-change rules (`compat-check.sh`) on a
fixture contract, the plugin release notes (`plugin-release-notes.sh`) on scratch plugins, the
plugin version raise (`plugin-bump.sh`) on a scratch tree with a stand-in `--list-unbumped`, the
scope of `check.sh`'s version gate (`components-scope.sh`: a `Cargo.lock` change asks about every
plugin, RD-1430-11), the
host liveness (`host-liveness.sh`) against scratch manifests and a stand-in `dig` and `curl`, the
application's release notes, their anchor and the release text (`release-notes.sh`) on a scratch
checkout, a wave merged after a release with the `CHANGELOG.md` and job index drivers, the row
mending of `archive-jobs.sh` and `release-sections.sh` (`merge-after-release.sh`) on a scratch
repository, the job index driver on the 1.24 case — an older branch merged after an archive run
(`job-index-merge.sh`) — on a scratch repository,
the package-manager files (`package-managers.sh`) on a fixture `SHA256SUMS`, the two releases'
files and checksums and the workflows' tag triggers (`release-assets.sh`) on a scratch download,
the hand-over to the signing job (`ci-plugins.sh`), the SBOM (`release-sbom.sh`) and the OSV questions
against a stand-in server (`advisories.sh`), the release's look at the advisories against a stand-in
for cargo-deny (`supply-chain.sh`),
the licence texts of the packages (`third-party-notices.sh`: what counts as one, the standard text
where a package has none, equal bytes for equal inputs, the refused licences) on scratch packages,
the release archive layout (`archive-layout.sh`) and the installer sources (`package-deb-rpm.sh`,
`package-msi.sh`, building the deb as well where nfpm is installed) on scratch archives,
the apt and dnf repositories (`package-repo.sh`) on fixture packages and a throwaway key,
the release build environment (`release-build-env.sh`) on a scratch repository, the wiki's and
the website's release branches (`release-branches.sh`) on two scratch repositories, the screenshot
tool's view list, target manifest, alt texts and delivery (`screenshots.sh`) on scratch targets,
its news server's session, yEnc articles, CRCs, NZB and throttle (`screenshots-nntp.sh`) on a free port,
its provider API's CA, certificate, tunnel and answers (`screenshots-tls.sh`) on a free port,
the workflows'
shape — no file over 500 lines, every called workflow's secrets declared and passed, the jobs
`ci-tree-greens.sh` names kept in `ci.yml` and the E2E and Recovery gates' in their own workflows,
every rust-cache step saying whether it saves, `save: true` in `rust` and `warm-cache` alone and the
linker variables in `rust-tests-cache` alone, every test on real plugin components in a run of
`ci-components.yml` (`workflow-shape.sh`, RD-1101-07, RD-1120-07, RD-1270-11, RD-1620-19), the
release's packager held to its job's SHA-256 before `publish` runs it (`release-packager.sh`), every
script at most 500 lines, a hard limit without a baseline (`file-length.sh`, RD-1190-07, RD-1280-22), the
`gate` job's outputs (`ci-gate.sh`) and the `rust` job's test groups (`ci-rust-tests.sh`) against
stubs,
the soak budgets (`soak.sh`) on recorded samples, the update manifest's schema-change flag
(`update-schema-change.sh`) on a scratch repository, the pinned actions
(`check-actions-pinned.sh`) on fixture workflows, whether they are current (`actions-outdated.sh`)
against a stand-in of the GitHub API, the SDK template versions and pin
(`check-sdk-templates.sh`) on a fixture tree, the export's gitleaks lookup (`public-gitleaks.sh`),
the tool manifest's liveness check (`tools-manifest-check.sh`) against a loopback server,
the tool manifest's signing script (`sign-tools-manifest.sh`) with a throwaway key and a stubbed
URL check, skipped without a built `rd-pack` and `rdownloader`,
the container's update helper under dash and BusyBox (`update-helper.sh`, about a minute),
and the Docker entrypoint's PUID/PGID rule (`docker-entrypoint.sh`) with stub binaries,
the session summary (`session-state.sh`) on a scratch
repository, and the scope boundary with the release's pre-bump green. A new test is a new
`scripts/tests/<name>.sh`, sharing the assertions in `scripts/tests/lib/expect.sh`; the loop
finds it by itself. It runs beside others, so it writes only into its own `mktemp -d`, takes a
port the system chose and judges no time; one that cannot gets its line in
`lib/script-tests-alone.list`.
`cargo fmt`, the capture-tree check, the map check and the component checks always run: they
are seconds.

**The preflight (RD-1110-15).** `check.sh --preflight` runs, alone, what compiles nothing:
`git diff --check`, the job layout, the version copies, the action pins, both release-note
checks, the container's Python tools (`docker-tools.sh`, PIPE-05), `cargo fmt --check`, the
`rd-api` test map and the Rust test inputs map, gitleaks over the tree the public export would
publish (tracked and new files minus `public-exclude.txt`, `.gitleaks.toml` applied; also under
`--full`), `bash -n`, shellcheck (in parallel batches), actionlint and every script test — about two
minutes. No lock, and no revision is verified; every
finding is in `failures` at once. A green preflight records its tree as the line `preflight <tree>`
in `<target>/.rd-verified-full/<checkout>`, beside `rust`, `web`, `clippy` and `windows` (RD-1120-06,
audit C2): a `--full` of a tree that differs from it only in documentation and the generated files
(`RD_GENERATED_FILES`, `lib/inert-paths.sh`), or HEAD's tree before a version bump (RD-1270-13) — not the documentation the preflight's own checks read,
`RD_PREFLIGHT_DOCS_PATTERN` (job files, release notes, the contributor notes and the documents that name the
wasm-tools version; PIPE-04) — skips bash -n, shellcheck, actionlint and the script
tests, which integrate.sh's preflight ran minutes before, and also the file checks that read the
tree alone (`git diff --check`, the action pins, both release-note checks, the released sections,
the container's Python tools), `cargo fmt`, both test maps and gitleaks, each as one skip line
naming the green (RD-1280-13). The job layout and the version copies still run: the first depends
on the environment (`RD_SKIP_JOB_LAYOUT`, `RD_RELEASE_VERSION`), the second on a bump or a
generator after the green. A `--full` records `preflight` for its tree itself. A second `--preflight` over a tree
a green covers the same way — that very tree, or HEAD's before a version bump — runs only the file
checks, which read the environment (the job layout) and the version copies, and ends; `--again` runs
all of it (RD-1270-13: the release ran it three times). The stages are `check.sh`'s own functions (`lib/preflight.sh`, `lib/script-checks.sh`),
so `--full` runs the same. A wave agent runs it before its report — it compiles nothing, so the
no-compile rule allows it — and `integrate.sh` right after the merges, before the gate, with
`RD_SKIP_JOB_LAYOUT=1` because `archive-jobs.sh` runs there as a generator. 1.10.1's third
integration round took six `--full` runs, each finding one new problem an hour in; each of those
problems is in this list. The release chain's first step runs it too (RD-1120-06), so a
documentation change that breaks a script test is found although it costs no `--full`. For an
integration branch that is a release candidate the coordinator starts `public-ci.sh <branch>` on
all three platforms in parallel with the local `--full`, not after it; every other wave's
`integrate.sh --public-ci` starts Linux and Windows beside it.

**Since RD-191-09** `actionlint` runs too, under `--full` and whenever `.github/` or `sdk/ci/` changed, and
`ci.yml`'s `scripts` job runs shellcheck and actionlint at pinned versions, so the lint no longer
depends on a machine having them (`docs/development.md#ci-setup-lint-and-the-release-day-runs-rd-191-09`).
The new libraries each have their test: the crash matrix (`lib/crash-matrix.list`, read by
`check.sh` and `ci.yml`; `crash-matrix.sh`), the files outside `crates/` that Rust tests read
(`lib/rust-test-inputs.map`, whose crates count as touched and which `--defer` refuses, held
against the sources by `lib/rust-test-inputs.py`; `rust-test-inputs.sh`), the JUnit flaky
annotations (`lib/junit-flaky.py`; `junit-flaky.sh`), the packaging half both package scripts
share (`lib/package.sh`; `package-lib.sh`), the stores' HTTP helpers (`lib/store-api.sh`, through
the store tests), the one workspace-version reader and list of its copies (`lib/workspace-version.sh`), the Unix
launchers' parity (`launcher-parity.sh`), what the stop scripts and container files wait for
(`stop-wait.sh`), `e2e.sh --build`'s job cap (`e2e-build.sh`),
`ci-tree-greens.sh` and `docker-tools.sh`. The job files' status words are checked by
`archive-jobs.sh --check` on every run instead of a Rust test a documentation-only change never
reached.

**`--full` runs everything** — the workspace, every `rd-api` suite, the crash matrix, web and
extension. It belongs at the end of a wave on
`development`, once, after the merges, and in the release chain (`release.sh` and
`release-pipeline.sh` call it). It records its green per half and by tree in
`<target>/.rd-verified-full/`, and `tag-release.sh` and `package-windows.sh` refuse a tree
without both halves, changes neither half reads excepted (`RD_UNVERIFIED_PACKAGE=1` builds a package
marked `UNVERIFIED.txt`, never one for the owner). A branch green is scoped and does not count.
The record of every checkout on the target counts, since a tree is content (RD-160-06), and
`--full` applies the gate's rule to itself: for content a `--full` green already covers it records
the green for this tree and HEAD, says which green it relied on and ends before taking the lock.
`rd_full_covering` looks for the very tree among all records and diffs only the 32 newest of a
half (`RD_FULL_CANDIDATES_MAX`), one git process each, the list read once per shell (RD-1270-06).
`--full --again` runs it anyway. What a half reads (RD-1120-06, audit C1; `rd_paths_read_by`):
`clippy`, `windows` and `rust` the Rust inputs — `crates/`, `plugins/`, the manifests and lock file,
the toolchain, `.cargo/`, nextest's and deny's configuration, migrations and every path
`lib/rust-test-inputs.map` names for a crate; `web` `web/`, `extension/` and `build-extension.sh`;
`preflight` everything but the generated files. Documentation — `docs/`, every `*.md`,
`.github/readme/`, minus `crates/rd-core/recovery-matrix.md`, `crates/rd-api/mcp-coverage.md` and
`crates/rd-notify/placeholders.md` — is
read by none (`rd_inert_path`, the one rule `check-scope.sh`, `--defer` and the GitHub record use).
So the generators' commit after the gate reruns no `--windows` unless it touched a Rust input, and
after a bump of version lines only the release chain reuses the `clippy` and `web` greens of the
tree before it as it does the `rust` one (audit A5; the web build and the extensions still run).
The `clippy` green of that tree is the `--full` run's: it lints what changed since the integration
gate's green, the migration baselines above all, and records the half (`lib/lint.sh`, RD-1410-04;
`tests/release-clippy-reuse.sh`).

**Every run ends with the time per stage, what it skipped and why,** and at branch level with the
reminder that `--full` is still due. Without that a branch green looks like a full one.

`--defer` is the deliberate postponement, for text, translations and appearance. It accepts only
`docs/` and `*.md`, `web/src/locales/**`, `web/src/assets/**`, and a `.vue` or `.css` change that
does not touch a `<script>` block — never a file a Rust test reads (`lib/rust-test-inputs.map`,
e.g. `en/logs.json`, RD-191-09); anything else is refused by name. It runs `git diff --check`,
the four-language locale parity test and the typecheck as the diff demands — and it
does **not** record a green. That is the whole mechanism: the change set of the next ordinary run
is measured against the last recorded green, so the postponed commits come along by themselves,
and `worktree.sh finish` and the release preflight refuse a branch whose HEAD no green run has
seen. The record is one file per checkout under `<target>/.rd-verified/`, not one file for the
directory, because `target/` is shared between checkouts.

**A follow-up round checks the delta** (RD-140-06). The boundary is normally the older of the
branch point and the last green; when the last green is a commit of this branch — past the branch
point and an ancestor of `HEAD` — it is the boundary itself, so a second round on an integration
branch checks what came after its green rather than everything since `development`. A green
`HEAD` does not contain (a rebase rewrote it) is ignored.

`RD_BASE=<branch>` compares against another base. `RD_NO_LOCK=1`, `RD_LOCK_WAIT` and
`RD_LOCK_FILE` are described above — and switching the lock off makes the `target/` stamp yours,
because `check.sh` only stamps when the checkout changes (`<target>/.rd-checkout`).

`pnpm run build` no longer type-checks. `typecheck` is incremental (`vue-tsc --build`),
`typecheck:full` is the non-incremental one that CI, both packaging scripts and every `check.sh`
run that touches `web/` use — `--defer` included (RD-150-22: the incremental one let two type
errors through to GitHub).

## The three traps worth knowing

`build-plugins.sh --list-stale` and `--list-missing` find the shared target on their own in a
feature worktree (RD-120-40): with `CARGO_TARGET_DIR` unset they take the main checkout's
`target/`, recognised through `git rev-parse --git-common-dir`, and export it so a build from the
worktree writes where the queries read. Before, a worktree without the variable reported all 72
components missing. A variable that is set still wins.

`api-contract.sh` exists because both halves of the contract are easy to get wrong silently: the
generator writes no trailing newline, and forgetting to regenerate the TypeScript types leaves
the frontend describing an API that no longer exists. Since 2026-09-23 it also stamps `crates/`
before building, because a third silent failure turned up: the worktrees share one
`CARGO_TARGET_DIR`, cargo gives the same workspace crate in two checkouts the same unit hash,
and the binary it ran had been built from a *different* worktree. The contract it wrote
described an API that checkout did not have -- three audit enum values from a branch none of
whose code was present -- and nothing about the output says so.

The stamping moved into `scripts/lib/lock.sh` the same day, once the same defect had been
fixed in two scripts one at a time and turned up in a third. `rd_take_lock` now stamps `crates/`
itself, so a script cannot be written without it; the marker keeps an unchanged checkout from
paying for it. It also stopped typechecking before it generates -- that typechecked the frontend
against the schema the run was about to replace, which deadlocks whenever a branch adds a route
and a view together.

It also stopped demanding a *current* `web/dist` that day. It needs a bundle only because
`rust-embed` reads one at compile time; the `openapi` subcommand serves no assets and
`pnpm run generate:api` is a pure transform over the JSON. Since a feature worktree does not build
the frontend, insisting on freshness turned a branch that changed a route *and* a view into a
hard stop with advice it could not follow. A stale bundle is now used as it is, and only a
missing one is fatal.

`worktree.sh` exists because a fresh worktree has no `web/node_modules` and no `web/dist`, and
`rust-embed` will not compile without the latter. `web/node_modules` is the worktree's own, a
`pnpm install --frozen-lockfile` from the shared store in a second or two (RD-150-14); until 1.5
it was a link to the main checkout's, and the unplugin generators resolved *through* it, so a
build inside a worktree rewrote the tracked `web/components.d.ts` and `web/auto-imports.d.ts` to
point at the other checkout. `web/dist` is still linked from the main checkout, the fast way to a
bundle `rust-embed` can compile; a build in the worktree needs the link removed first
(`rm web/dist`), or it writes into the main checkout's. A worktree with a `web/dist` of its own
that builds in the main checkout's target is refused by `check.sh`, the package scripts and
`e2e.sh --build`, and `worktree.sh check` warns (`lib/web-dist.sh`, RD-1120-06): rust-embed's debug
build keeps serving the `web/dist` it was first compiled through, the main checkout's, and cargo
and sccache never notice the switch. `finish` discards a rewrite of the
declarations before merging; `check` reports it on demand.

`i18n-key.sh` splits a dotted key into a nested group — `plugins.type.oauth` becomes
`plugins → type → oauth`, which is what `plugins.json` wants and what `server.json` must never
get. A backend code *is* one literal key: `translateServerMessage` looks up
`server.codes.<code>`, so a code added as `codes` plus a sibling `proxy: { deleted: … }`
resolves nowhere — in all four languages at once, which is precisely what the cross-language
parity test cannot see. Six proxy codes sat like that until
`web/src/i18n/sourceKeys.test.ts` was written to check the catalogues against the code that
produces the keys.

Since RD-120-24 a backslash escapes a dot, so a server code goes through the script like any
other key — quoted, so the shell keeps the backslash:

    scripts/i18n-key.sh server 'codes.collector\.check_no_resolver' Kein Keine Ninguno Aucun

Forget the backslash and the script refuses rather than building the group: it will not open a
subgroup inside one whose keys already carry dots, and it prints the escaped form to use. That
signature is deliberately narrow — only `server.codes` and `plugins.incompatible.reason` have
it; the 407 ordinary groups that merely hold strings still take new subgroups normally.

`migration-pin.sh` exists because sqlx checksums every byte of an applied migration and an
installation refuses to start once one changes (RD-120-41). The test
`crates/rd-db/tests/database/migration_checksums.rs` fails on a migration without a pin and names this
script with the file; without arguments it pins every migration that has none. It is its own
script rather than a flag on `check.sh` because it writes a tracked file, and `check.sh` only
ever verifies. It refuses a file that differs from its existing pin instead of rewriting the
pin — the way out there is a new migration. The file is plain `sha384sum` output, so
`(cd crates/rd-db/migrations && sha384sum -c ../migrations.sha384)` checks it without a build.

## What the scripts deliberately do not do

- **No script builds the plugin repository index.** `release-pipeline.sh` signs the plugins
  locally, but the packages a release publishes are the ones the release workflow builds and
  signs, and the index names each by the digest of those bytes — an index built here would
  describe components that were never published. `.github/workflows/release.yml` builds and
  verifies `rdownloader-plugin-index.json` in its `plugins` job instead (RD-140-01), with
  each package's notes from `plugin-release-notes.sh` (RD-1140-03) and URLs into the plugin
  release `plugins-vX.Y.Z`, and `publish` attaches it to the application release; by hand
  it is `rdownloader plugin index build dist/plugins --out <file> --key <repository key>` (or the
  same with `rd-pack`; `--previous <published index>` keeps the last version per plugin contract,
  RD-1260-02, as the release passes the latest release's index), see
  `docs/plugins.md#plugin-repository-index`.
- **`check.sh` does not run `cargo clippy --workspace --all-targets --all-features` by default.**
  That single command has taken the machine into swap and required a hard restart. Branch level
  lints the touched crates by itself (`rd-api` only the binaries of its selected suites);
  `--clippy <crates>` names others, and `--clippy-all` runs the full sweep at `JOBS=2` when you
  really want it and nothing else is running. `--gate` runs it with the Windows lint, both
  `--keep-going`, at the one point of a wave where every crate changed: `integrate.sh` after the
  merges (RD-1100-13).
- **The packaging scripts never touch `artifacts/*/vendor`.** Those are downloaded third-party
  helper binaries (`ffmpeg`, `yt-dlp`, `unrar`, …), not build output.
- **`docker.sh` exists because three things go wrong otherwise.** `dist/plugins` is gitignored,
  so a fresh clone builds an image with no bundled plugins at all; `cargo build` inside the
  image would use every core; and Docker Desktop writes a `credsStore` pointing at a Windows
  `.exe` that cannot run with WSL interop off, which makes every pull fail with
  `exec format error`. The script warns about the first and handles the other two.
- **`build-plugins.sh` takes each plugin's version from its own `manifest.toml`,** not from the
  workspace version. Installed jobs pin the plugin version they were resolved with, so
  re-packaging must not move a plugin to a new version as a side effect.
- **A packaged plugin replaces its own older packages.** The file name carries the plugin's
  version, so a bump writes a second file instead of overwriting the first, and the count check
  in `package-linux.sh` and `package-windows.sh` then aborts on the surplus — that is what
  `44 packaged, but 43 plugins have a manifest` meant. `build-plugins.sh` removes the superseded
  packages of the same plugin after the new one is written, so `dist/plugins` holds exactly one
  `.rdplug` per plugin. It removes them afterwards on purpose: a build or a packaging step that
  fails leaves the previous package in place.
- **The sweep skips a plugin whose `min_app_version` is newer than this build,** because
  `plugin package` refuses such a package outright. That is the normal state for a plugin
  written against the release being prepared: the workspace version only moves in the
  `chore(release)` commit. `build-plugins.sh --list-packageable` answers which plugins that
  leaves, and the two packaging scripts, CI and the release workflow all ask it rather than
  keeping their own copy of the rule — so it clears itself at the version bump. Naming a plugin
  explicitly still tries, and fails with the packager's own message.
- **The examples are built, never bundled** (RD-150-20). `plugins/example-*` are left out of
  `--list-packageable` and of a signed sweep, and a signed run removes an example package left in
  `dist/plugins`; `--development` still packages them. `--list-examples` names them, and CI
  packages and conformance-checks them unsigned so they stay current.
- **The packager is `rd-pack`, built in `release-test`** (RD-150-20): the `plugin` commands of
  `rdownloader` with the same arguments, without `rd-api` and the queue, so signing no longer
  waits for a release build of the whole service. `release-test` rather than debug, because
  `plugin package` compiles each component with Wasmtime.
- **`build-plugins.sh --list-stale` names the built components not built from these sources,**
  and `check.sh` asks it right after `cargo fmt` and refuses to go on. `cargo test` never builds
  components and `target/` is shared, so a merge or another worktree leaves a component beside
  sources it was not built from, and the contract tests then fail on behaviour fixed long ago.
  The tests say so themselves — `rd_plugin_host::artifact` is where the rule lives — but well
  into the run. Since RD-120-58 the question is asked by **content**: every build through this
  script writes `rd_plugin_<name>.wasm.src-sha256` beside the component, the hash of its sources
  (the plugin crate, its shared plugin libraries, the WIT — sorted paths and contents, no file
  times) and of the component itself, and the dependency hash (registry packages, root
  `Cargo.toml`, compiler, wasm-tools). Stale means no stamp, a stamp for other bytes (a bare
  `cargo build`, which writes none), other sources or other dependencies. File times used to name every
  component after each checkout; a checkout now names nothing. `--components-only [names]`
  builds and stamps without signing — without names, whatever is stale or missing — and touches
  the sources of each component first, so cargo compiles it from this checkout rather than
  calling another checkout's fingerprint fresh. All selected components are built in **one**
  `cargo build` with every `-p` under the same `-j` (RD-130-17), so its memory depends
  on `JOBS`, not on how many plugins are named; if that call fails, the plugins are built one
  at a time up to the first failure, which is named, and the run fails. Each core module is then
  made a component by `wasm-tools component new` (RD-1110-08), the exact version
  `WASM_TOOLS_VERSION` in `lib/plugin-stamp.sh` pins — the script refuses another, because it
  decides the component's bytes. `--source-hash <name>` prints the hash, and a
  unit test in `artifact.rs` holds the script and the Rust side to the same value.
  `--cache-key` prints the component cache's key for CI (RD-150-10): `deps=` over
  the registry half of `Cargo.lock`, the root `Cargo.toml` without the workspace version and
  `.cargo/config.toml`, and `sources=` over every plugin's source hash.
- **`build-plugins.sh --list-missing` names the components that were never built here,** which
  `--list-stale` does not: a file that is not there has no content to compare. `check.sh` asks
  both first and builds what they name under its own lock before any test (RD-1100-13; until
  then it stopped with the command to type), because until RD-108-16 a missing component was the
  quiet case — every contract test returned early and counted as passed, so a fresh worktree
  reported a full green suite without loading a single component. They fail now instead; a checkout
  without the wasm toolchain leaves them out with `cargo nextest run -P no-components`, which
  counts them as skipped.
- **Same version, same content (RD-120-47).** An installation only takes a bundled package whose
  version is newer than the installed one, so a plugin that changed and kept its version never
  arrives — six did on 2026-09-23, and the owner's instance ran their old code. A signed
  `build-plugins.sh` therefore refuses to package a plugin whose `<name>-<version>.rdplug`
  already exists with a different `manifest.toml`, `component.wasm` or locale file, names the
  plugin and the version to raise, packages the rest and fails at the end. It compares the
  members byte for byte (`unzip -p … | cmp`), never by re-signing, against the package it would
  replace and against the main checkout's `dist/plugins/` — a feature worktree's own is empty.
  The same content at the same version is a plain rebuild and passes, so the routine re-sign of
  everything does not trip it. `--development` is exempt: unsigned packages are never shipped.
  `build-plugins.sh --list-unbumped [name…]` asks the same question without building or
  signing, printing `<name> <version> <member> <package>`; `check.sh` asks it right after the
  staleness check, for the plugins the change touches (all of them for `--full`, a shared plugin
  library, the WIT contract, or a workspace crate the plugins link — `rd_plugin_linked_crates` in
  `lib/scope.sh` reads that set from the manifests' path dependencies: today `rd-plugin-api` and
  `rd-plugin-types`; `rd-core` no longer, since RD-1190-08). It compares with `dist/plugins/` and with the packages of the last
  release, which `scripts/released-plugins.sh` fetches into `dist/released-plugins/`, signatures checked; without those
  of the newest release tag it fails and names that command (RD-1740-01). `RD_PLUGIN_PACKAGES` points the query
  elsewhere, which `crates/rdownloader/tests/plugin_version_guard.rs` uses, and `none` compares nothing, on purpose. The honest limit: `target/` is shared
  between worktrees, so a component another checkout built can differ for that reason alone —
  rebuild it from here before raising a version for a plugin you never touched.

## Order for a release

```bash
# 1. by hand, committed on development in the main checkout (preflight refuses a dirty tree):
#    CHANGELOG.md's `## [1.4.0] - <date>` section, docs/roadmap.md naming 1.4.0, README.md and
#    docs/feature-list.md where features moved, the job files' status and checkboxes
# 2. the wiki pass in ~/projects/rdownloader.wiki from that CHANGELOG section, committed there —
#    prepare-public exports it, and docs-gate holds its contract, plugin count and contract
#    reference (scripts/wit-reference.sh --wiki) to the sources
scripts/release-start.sh 1.4.0              # detached: web build, release-pipeline.sh 1.4.0
scripts/release-pipeline.sh 1.4.0 --resume  # after fixing the step that failed, or after the pushes
scripts/release-start.sh 1.4.0 --push       # the same, plus the public CI run and the pushes
```

The chain writes the version (`set-version.sh`), the mechanical facts of the documentation
(`doc-facts.sh`), the job archive (`archive-jobs.sh`), the release commit, the merge into `main`
and the tag; it pushes nothing without `--push`. The steps are below.

**The wiki is part of the tag, not of "later".** `~/projects/rdownloader.wiki` is the user
handbook — a separate GitLab repository, English, for people who use and operate rDownloader
rather than change it; `export-wiki.sh` publishes it as the GitHub wiki. Done at each tag, the release's own `CHANGELOG.md` section is the whole
input and it is a transcription. Skipped, it stops being one: in September 2026 the wiki had gone
five releases without an update, and catching up meant re-deriving each page from the sources and
checking every interface term against `web/src/locales/en/`, because several pages described
screens that no longer existed. It is published, so the push is the owner's decision.

**Every release gets a tag, and the tag gets pushed.** That is the rule from 1.0.5 onwards, decided
on 2026-09-08 after `v1.0.5` sat on one machine and `v0.9.2` had never left it at all — a release
nobody else can name is one nobody else can check out. `tag-release.sh` itself still never pushes,
because it cannot know whether the commit it tags is the one that ships; pushing stays the separate
step above.

The releases before that are **deliberately left untagged** and are not to be filled in:
`0.6.1, 0.7.0, 0.8.0, 0.9.0, 0.9.1, 0.9.3` … `0.9.8` have no tag, and picking a commit for each of
them now would be guesswork written down as fact. `CHANGELOG.md` remains the record for those.

`release.sh` is the manual variant of the chain, kept beside the pipeline (owner's default,
RD-191-09) — version, `check.sh --full`, both packages, no commit and no tag — and still builds a package set on its own; `--plugins` signs the plugins as well,
`--no-checks` skips the test run. A release is cut with the pipeline.

The changelog, the roadmap and the job files stay by hand on purpose: they are judgement rather
than mechanics. What is mechanical — a version, a date, a count, a contract — is written by a
script, so it cannot be forgotten.

### The pipeline

`release-pipeline.sh` runs the release to the tag for when nobody is watching the output scroll
past, and adds the part that matters when nobody is: proof.

```bash
scripts/release-pipeline.sh 1.4.0            # everything up to the tag
scripts/release-pipeline.sh 1.4.0 --resume   # continue after fixing a failed step
scripts/release-pipeline.sh 1.4.0 --plan     # print the steps and stop
```

Every step's raw output appends to `artifacts/release-evidence-<version>.log`, together with a
marker carrying the run's nonce, the step's exit status and how many bytes it wrote. Before the
tag, `evidence-gate` reads that log back and refuses unless every earlier step has a record from
*this* run that exited zero and actually produced output. Three failures it is built to catch:

- a step whose exit status was lost in a pipe — statuses come from `PIPESTATUS[0]`, and output is
  teed rather than filtered;
- a green read out of a log left behind by an earlier attempt — markers from another nonce do not
  count;
- a step that exited zero silently — no output is treated as missing evidence, not as a pass.

Each marker also carries `tree=`, the working state the step left (PIPE-09). A `--resume` compares
it with the tree it finds: the same tree keeps every green step; a different one — a fix between
the stop and the resume — writes `##RD-TREE-CHANGED`, and each green step is judged by what it
reads (`step_reads`, RD-1270-12, on the path classes of `rd_paths_read_by`): `test` the Rust
inputs and what the preflight reads, `clippy` the Rust inputs, `web` the web half, `sign-plugins`
the Rust inputs (plugins, WIT, the crates the components link and the signer is built from), each
package the Rust inputs, the web half without its tests, `README.md`, `LICENSE`, `resources/`, its
launchers and its packaging scripts; every other step reads every path. A step whose inputs the
diff between its marker's tree and the tree found misses is carried: a marker behind the change
line names the tree found as `tree=` and the green's own as `reused=`, and every read of it —
the evidence gate's included — checks that diff again. Every other step runs again, so
`artifacts/` never holds packages of a tree whose package inputs changed: a fix under `web/e2e/`
leaves `sign-plugins` and both packages green, one under `crates/` does not. `preflight`, the
start gate, stands: it wants a committed tree, and its checks run again inside `test`'s
`check.sh --full`. The steps after the merge — the local check, `public-ci`, the packages — are judged once
more against the tree the checkout then has, before they are skipped and in the evidence gate
(`step_on_tree`, RD-1620-21).

**The local check runs beside the candidate** (RD-1620-21, `run_release_checks` in
`lib/release-lanes.sh`). Version, documents, job archive, release commit and merge come first; then
`test`, `clippy`, `web` and `sign-plugins` run one after the other in one lane and `public-ci` in
the other, both on the merged commit. `evidence-gate` wants both for that tree. Each step writes a
part log; the pipeline's own shell files it in the evidence log as one block when the step ends, with
that step's exit, bytes and tree. A red local step ends the wait for GitHub
(`RD_PUBLIC_CI_STOP`), deletes the candidate's branch and says that its run is not used; a red
candidate lets the local check end, so that a `--resume` keeps its greens. Either ends the chain.
Without `--push` there is no candidate and the steps run in turn.

With two lanes or more (`RD_LANES`, default 3) `build-linux` and `build-windows` run at once, Windows in
`target/lanes/windows` under a lane of its own, both with `--skip-web` on the `web/dist` the
`web` step built. Before either starts, also on a `--resume`, the chain rebuilds a `web/dist` that
`web-dist-stale.sh` calls stale (`rd_release_web_dist`, RD-1130-01): a version bump or the switch
to `main` and back rewrites `web/package.json` after the web step, which a `--resume` skips as
green. Each writes a part log (`<evidence log>.<step>.part`, named at the start for
`tail -f`); when both have ended the evidence log gets each in turn with the same header and
marker a serial step gets, so the gate cannot tell the difference. `RD_LANES=1` runs them one
after the other as before. The first parallel release cross-builds Windows from scratch in the
new directory; `target/x86_64-pc-windows-msvc/release/` in the shared target is then no longer
used by the chain.

`push-targets`, with `--push` the first step of all, runs `release-push-targets.sh` (RD-1650-02): a
remote that is away, takes no push, has moved on or already has the tag stops the chain before
anything is built. Every `--resume` before the tag asks again.

`advisories` runs `supply-chain.sh` right after `preflight`, before the release commit, and with
`--push` `advisories-again` runs it once more right before the candidate is exported (RD-1640-01):
the candidate of 1.63.0 found three advisories of the night before on GitHub, after Linux and macOS
were green. The databases change without the tree, so a green of either step never counts for a
`--resume`, also on an unchanged tree; only once the tag is made are they not asked again, so that the
halt for the pushes can end. An open finding stops the chain with exit 1, a database that does not
answer with exit 2 and that reason: `--resume` asks again.

`compat` runs `compat-check.sh` after it (RD-170-08): a break of the REST API or
the plugin contract since the last release that `scripts/compat-breaks.toml` does not list for
this release, and a WIT break without the package version bump that versions it, stop the chain
before the hours of test and packaging. The acknowledgement is a committed decision with its
reason, so the fix is a commit and `--resume`, never a flag.

`test` does not repeat a full Rust run the tree already had (RD-140-06): when a `check.sh --full`
green of the Rust half is recorded for the tree before the bump — the commit the chain started from,
`RD_PREBUMP_BASE` — and since then nothing changed but documentation and lines carrying the old
workspace version in the version files, the step names that green in the log and carries it to the
bumped tree. Any other change, and `check.sh --full` runs, both halves beside each other; `clippy`
and `web` then find what it recorded. After a reuse the tests that read the
version (`lib/version-tests.list`, kept complete by `repo_lints/version_tests.rs`; the release's
migration-baseline files among them, which GitHub does not run again, RD-1560-28) still run with
it, one nextest run per line; a red one makes the step red (RD-1300-06). Until RD-1620-21 `release-start.sh` ran a `--full` before the pipeline, and GitHub waited
for it. A `--full` green on `development` that includes the migration baselines still saves the run.

From `merge-main` on the checkout stands on `main`, which the local check, `public-ci`, `evidence-gate` and `tag`
need; an exit trap switches it back to `development` when the chain ends, green or failed, and
says so, and `--resume` goes back onto `main` before continuing past `merge-main` (RD-160-06: on
2026-09-28 a checkout left on `main` took two commits by accident).

`public-ci` runs beside the local check, before `evidence-gate`, and only with `--push`: it exports the merged
candidate to the branch `ci/<version>` of the public repository, waits for GitHub's CI on that
commit to end — Linux, Windows and macOS, which this machine cannot run — and refuses the tag
when it is red. Only the platforms no recorded green covers are dispatched (RD-160-06): the
candidate is its wave's integration tree plus a version bump and documentation, which counts as
the same content, so after the wave's Linux-and-Windows gate macOS runs alone, and with every
platform on record the step passes without a run and names the greens. A finished green run
already on `ci/<version>` whose commit carries the same exported tree — what a chain that ended
during the wait leaves, a restart for instance — is recorded and not dispatched again, image by
image and workflow by workflow (`rd_public_ci_adopt`; `RD_PUBLIC_CI_ADOPT=0` dispatches anyway);
`public-ci.sh` adopts the same way on `ci/<branch>`. The candidate's export makes the same
commit again for the same tree, so a red run of an earlier attempt lies on the commit the new
runs are dispatched for: the runs already there are read before anything is dispatched and not
waited for, named with their ids (`rd_public_ci_earlier`, RD-1550-01). ci.yml is dispatched first,
and the release workflows only once its `rust (<image>)` jobs are on their runners, or after
`RD_PUBLIC_CI_HEAD_START` seconds (600; `rd_public_ci_head_start`, RD-1560-30): dispatched
together, they took the account's runners while `rust (windows-2025)` waited for `web`, and it
started at +11 min in 1.55.0. `public-ci.sh --release-workflows` orders them the same way. The ids
`gh workflow run` answers with are followed from the first look, whether GitHub lists the runs yet or not; one it does
not answer for is neither green nor red and is waited for (RD-1720-04). There is no fixed
deadline for a run that is going (RD-150-10; every job carries
its own `timeout-minutes`): only a run that has not appeared after 15 minutes
(`RD_PUBLIC_CI_TIMEOUT`) or is still going after six hours (`RD_PUBLIC_CI_CEILING`) fails it. The branch is deleted when
the wait ends, green or red — the public repository keeps no branch but `main`; a failed run is
read by its id (`scripts/ci-log.sh`). A job GitHub cancelled because no runner took it is named
apart from a failed one (RD-1580-04): it still holds the tag, but nothing needs fixing. Once its
run has ended, the wait runs only the missing jobs again by itself (`gh run rerun <id> --failed`,
`lib/public-ci-rerun.sh`, RD-1670-04, RD-1750-03): the first time after `RD_PUBLIC_CI_RERUN_PAUSE`
seconds (300), then every ten minutes, for twelve hours (`RD_PUBLIC_CI_RERUN_FOR`) and at most
`RD_PUBLIC_CI_RERUNS` times (48; GitHub allows fifty). The other runs are watched meanwhile, and the branch stays. A job that failed ends the
wait at once and is never run again, nor is anything beside it. Without a runner in any attempt, or when
GitHub refuses the rerun, the chain ends with exit 69 and says so instead of calling the
candidate red; it prints the command, which also works with the branch gone, and `--resume` then
takes the green run over. `RD_PUBLIC_CI_RERUNS=0` switches the reruns off: the wait ends red at the first
job without a runner and only prints the command. `public-ci.sh` waits the same way. While the branch exists
the candidate is public before it is a release; that is the price of the check. Needs `gh`,
signed in to github.com.

`prepare-public` runs after the tag and hands it to `export-public.sh`: the public repository at
`github.com/degoya/rDownloader` carries one commit per release and no history, built from `git
archive` of the tag minus the paths `scripts/public-exclude.txt` names — the whole developer
documentation under `docs/` and the working card for coding agents. What stays must not link into
what went: `lib/public-links.py` refuses a Markdown or HTML link into an excluded path and a GitHub
address of the repository pointing at one, and `tests/public-links.sh` holds it against its cases.
A foreign source that was read is named (RD-1730-02): `lib/named-sources.py` holds every line of
`named-sources.txt` (our file, project, their file, licence) to the head of our file and to `NOTICE`.
Nothing public names a release page (RD-1480-23): `lib/public-names.py` refuses a name from `release-site-names.txt`
outside its allowlist (path, expression, reason per entry), both left out of the export, and
`tests/public-names.sh` holds both guards; tests and comments use `*.example` hosts.
The tables tests read therefore sit beside their code (`crates/rd-core/recovery-matrix.md`,
`crates/rd-api/mcp-coverage.md`) and the README's screenshots under `.github/readme/`. gitleaks scans the exported tree before anything is
committed, with the known fixture findings allowlisted in `.gitleaks.toml`, and a line that
names the internal planning — a job file under the roadmap, the working card for coding agents —
ends the export before its commit (`rd_public_check_planning`, RD-1600-07). The export is committed
and tagged in the local clone (`RD_PUBLIC_DIR`, `~/projects/rDownloader-public` by default);
`push` publishes it. The same step then runs
`export-wiki.sh`: the user handbook goes to the repository's GitHub wiki
(<https://github.com/degoya/rDownloader/wiki>) as one "Handbook for <version>" snapshot, converted
from the private wiki's GitLab form — `Home.md` and `_Sidebar.md`, page links by base name,
image paths relative to the wiki root — into a local clone at `~/projects/rDownloader-public.wiki`.
It refuses two pages with the same base name, any link to a page or file that does not exist, and
a link to the repository at a path `public-exclude.txt` names — `docs/` is not public, so what a
reader needs from it has a wiki page: *Building from source*, *Plugin reference*.
Private material stays in the one source, marked: a page whose first line is `<!-- private page -->`
is left out together with every sidebar or footer list item linking to it, and the lines from a
`<!-- private -->` line to the next `<!-- /private -->` line are removed. A public page linking to
a private page or to a heading of a removed section, an unclosed, nested or unopened marker, a page
marker below the first line and marker text anywhere else are refused, so no marker is published.
Last, `update-website.sh` brings rdownloader.net to the version: it sets the site's
`app/data/release.json`, from which the site derives every release link, runs the site's tests
and generator and commits "Release <version>" in the site's repository. It never deploys: its last line names the built `.output/public/`, which the owner
uploads to the web host by hand.

`push` is the last step and the chain's only one that publishes (RD-1620-21). `prepare-public` leaves
`artifacts/release-refs-<version>.tsv`: every ref with its repository, the prepared id and why it
stands where it does. The order is GitLab `main`, `development`, tag (nothing is public that the private side
does not have); the public `main` before its tag (the workflows that follow the tag's Release run
are read from `main`), the tag, which starts `release.yml`; the GitHub wiki; the website, which links both. With `RD_RELEASE_PUSH_BY=person` the
step pushes nothing: it prints all commands at once and the chain ends with exit 75. With `chain`, the
default, it pushes in that order and falls back to the same list at the first refusal. Then, and on
every `--resume`, each remote is read with `git ls-remote`; a ref that is missing, different or not
answered is named with its command, and only when all match does the chain end. `--resume` keeps the
`--push` and `--local` the run was started with. Until then leave the checkout as it is: a new commit
on `development` is another tree, for which the steps would run again.

A pre-release, `X.Y.Z-beta.N` and no other form (`lib/release-tag.sh`: `rd_release_version`,
`rd_is_prerelease`), runs the same chain without `merge-main`: the tag goes on the release commit
on `development`, `push` sends `development` and the tag only, and `prepare-public` runs
`export-public.sh` alone. `export-wiki.sh` and `update-website.sh` refuse a beta outright, so the
handbook and the website wait for the stable release. `tests/release-evidence.sh` and
`tests/export-wiki.sh` hold both halves (`docs/development.md`, *Pre-releases (beta)*).

`commit-guard` stages the release and refuses any symlink, or any `node_modules/`, `dist/`,
`artifacts/`, `target/` or `.rdplug` path, before the commit exists and again on the merged tree.
It is the second line behind `.gitignore`, and it catches what a `git add -f` or an edited ignore
rule would let through.

`smoke` runs `release-smoke.sh`: the freshly built binary, a throwaway database on a free port,
the real API — including the check that a protected route still refuses an anonymous caller — and
then the real UI in Chromium, driven by the Playwright in the npx cache against the browsers in
`~/.cache/ms-playwright`.

`doc-facts` runs `doc-facts.sh` before `docs-gate` (RD-140-24): the feature list's date and
source version, the bundled-plugin count, the MCP tool count and the plugin contract
`rdownloader:plugin@X.Y.Z` in `README.md`, `docs/` and `sdk/README.md` are written from
`Cargo.toml`, `plugins/*/manifest.toml`, `TOOL_POLICY` in `crates/rd-api-mcp/src/policy.rs` and
the WIT package line. It comes before the release commit, which takes its lines. `docs-gate` then runs `doc-facts.sh --check`, with the user wiki
(`RD_WIKI_SRC`, default `~/projects/rdownloader.wiki`) when it exists — the wiki is another
repository and is written in the wiki pass, not by the chain — and `wit-reference.sh --wiki
--check` beside it (RD-160-04): the plugin reference's generated contract part has to match the
WIT, so a contract change whose wiki pass skipped `wit-reference.sh --wiki` stops the release
here. Without a wiki it reads the WIT strictly, as CI does. Each fact sits behind an anchor, the
sentence around it; a reworded sentence is a refusal naming the file, never a silent pass.

`archive-jobs` runs `archive-jobs.sh --release <version>` right after `docs-gate` and before
`commit-guard`: the jobs this release finished move into the jobs archive, with their
links and index rows, and `commit-guard`'s `git add -A` takes them into the release commit. The
working file of the release being cut counts as tagged, since the tag comes later. With nothing
due it says so and passes. `plugins/` is never rewritten — a plugin comment naming a moved job
keeps the old path rather than forcing a version bump and a rebuild.

The judgement stays where it was. `docs-gate` refuses a release whose changelog, README and
roadmap have not been brought up to date, but it will not write them. The changelog is compared
with the last shipped release, the highest `vX.Y.Z` tag under the version being cut
(`lib/release-tag.sh`, which `compat-check.sh` picks its base with) — not with `git describe`,
which on development answers an old tag because the release tags sit on main's merge commits. And the pipeline stops at
the tag: `--push` exists, and publishing remains a decision rather than a step.
