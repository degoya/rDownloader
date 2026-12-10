# {{PLUGIN_NAME}}

A `resolver` plugin scaffolded by `rdownloader plugin new --type resolver`. Turns a hoster link into
a downloadable address, checks whether links are alive and reports on the account.

Read [the `resolver` section of the plugin
reference](https://github.com/degoya/rDownloader/wiki/plugin-reference#resolvers) before changing
it: it describes what the host promises this type and what it refuses.

[Writing a resolver plugin](https://github.com/degoya/rDownloader/wiki/resolver-plugin)
in the handbook walks from this scaffold to a signed package in a repository of your own.

## What is here

- `src/lib.rs` — which links are yours, with tests
- `src/guest.rs` — account check, `resolve`, `check`, `hosters`
- `manifest.toml` — identity, capabilities and limits; `plugin_type = "resolver"`
- `CHANGES.md` — the release notes, a `## <version>` section per version in one to three
  sentences for the people who install it
- `locales/en.json` — the translations of every failure code the plugin reports
- `wit/rdownloader.wit` — the contract, a copy of the one rDownloader speaks

It asks for `secrets` (the account's password slot) and `net_http` (the hoster's domains). Ask for
exactly what you use: the plugin manager shows the grants to the person deciding whether to install
it.

A resolver for many sites that fetches from each claimed host and its subdomains, and from nothing
else, can write its hosts once: leave `download_domains` out and write `[capabilities.net_http]`
without `domains`. `rd-pack plugin package` (1.56.0 or later) then writes both lists into the
package it signs, each `match_domains` host followed by `*.<host>`; `match_domains` must hold plain
host names for that.

## Two rules worth knowing first

- Answer `premium: true` only where the check read a subscription.
- Claim narrowly: a resolver that claims links belonging to nobody fails conformance.

## Build, test, package

```bash
cargo test
cargo build --release --target wasm32-unknown-unknown
wasm-tools component new target/wasm32-unknown-unknown/release/{{PLUGIN_SLUG}}.wasm \
  -o target/{{PLUGIN_SLUG}}.wasm
rdownloader plugin package --manifest manifest.toml \
  --component target/{{PLUGIN_SLUG}}.wasm \
  --locales locales --key plugin-signing.key --output {{PLUGIN_SLUG}}.rdplug
rdownloader plugin conformance {{PLUGIN_SLUG}}.rdplug --json
```

`cargo test` runs the unit tests on your own machine, without a WebAssembly toolchain.
`cargo build` makes a WebAssembly core module that carries the world `src/guest.rs` generates, and
`wasm-tools component new` turns it into the component — no WASI adapter, the plugin imports
nothing but the contract. Use the wasm-tools version the SDK's `ci/plugin.yml` installs, the one
rDownloader's own plugins are made with.
`plugin-signing.key` is yours alone: keep it out of version control. Signing, the reusable CI
workflow and publishing in a repository of your own are in the SDK's `README.md` and the [plugin
reference](https://github.com/degoya/rDownloader/wiki/plugin-reference).

## License

What the scaffold came with — this template and the contract in `wit/` — is under the MIT license
(`LICENSE`); keep that file with it. `license` in `Cargo.toml` and `manifest.toml` is what you
declare for your plugin.
