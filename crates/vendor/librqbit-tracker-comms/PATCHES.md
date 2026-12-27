# librqbit-tracker-comms 9.1.0, modified

This is the crate `librqbit-tracker-comms` 9.1.0 as published on
<https://crates.io/crates/librqbit-tracker-comms/9.1.0>, from
<https://github.com/ikatson/rqbit>, commit `4309d38769ef93f6ee4f01a1ab147009a197fa8f`, folder
`crates/tracker_comms`. It is licensed under Apache-2.0 (`LICENSE`), and so are the changes made here.

`Cargo.toml` of the workspace puts it in the place of the published crate (`[patch.crates-io]`).

## Changes (RD-1620-15, December 2026)

- `src/announce_guard.rs` is new: the program can set the HTTP client announces are made with, which
  addresses may be asked, and how long and how large an answer may be.
- `src/tracker_comms.rs`: an announce follows that guard. An answer is read up to a limit and within a
  time, also when no guard is set. An interval below five seconds counts as five, as over UDP.
- `src/lib.rs` exports the guard.

## Changes (RD-1700-01, December 2026)

- `src/address_family.rs` is new: it tells "the system has no such address family" from every other
  error of a new socket. `src/lib.rs` exports it.
- `src/tracker_comms_udp.rs`: on a system without IPv6 the socket for UDP trackers is an IPv4 one. The
  published crate gives up there, and with it the whole session.

Everything else is unchanged.

## Updating

When `librqbit` moves to another version, copy that version's crate here again and make the same
changes; `diff -r` against the unpacked published crate shows them. Cargo warns about an unused patch
when the versions no longer meet, and `rd-torrent` then does not build, because it uses the guard. If
the published crate offers the same limits itself, remove this copy.
