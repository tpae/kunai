# Dependencies

What kunai is built from, how it is checked, and when an exception is allowed.

## The checks

`scripts/verify.sh deps` runs both, and CI runs it on every pull
request, every merge and every Monday, because an advisory can appear without a change here:

- `cargo audit` compares `Cargo.lock` with the RustSec advisory database.
- `cargo deny check` (`deny.toml`) does the same with the reasons for
  exceptions, and checks licences, sources (crates.io only) and banned crates
  (no OpenSSL: TLS is rustls everywhere).

The browser app uses no npm package. Its scripts are the files in
`crates/kunai-server/static`, and its WebAssembly is built from this workspace.
Playwright is used by the tests only.

## Exceptions

An advisory is an error. It is fixed by an upgrade, and if there is none, by
removing the crate. An exception needs all of these, written in `deny.toml` next
to its ID and repeated for `cargo audit` in `.cargo/audit.toml`:

1. **Why it does not matter here**: which code of kunai uses the crate, and
   why the fault cannot be reached, or that there is no fault (an unmaintained
   crate).
2. **What would end it**: the upgrade or the change that is waited for.
3. **A date**, at most four months away, on which somebody looks again.

There is no exception for a fault that data from a stranger can reach. The
instance is taken off the internet, or the feature is turned off, until it is
fixed.

A licence that is not on the list needs an exception that names the crate and
says what the licence asks for.

## Today

| Exception | Reason | Look again |
| --- | --- | --- |
| RUSTSEC-2026-0543, `chrono` is unmaintained | No known fault. Only `object_store` uses it, to read times in an S3 store's answers | when `object_store` drops it, by 2027-03-31 |

## Licences

kunai is under the MIT licence ([LICENSE](../LICENSE)). `cargo deny` lets in only licences that allow use in an
MIT program. Of the 347 crates of others that the workspace can use on any system, 311 are under MIT or offer it. The rest ask for a notice (Apache-2.0,
BSD, ISC, Unicode-3.0, Zlib), and three for a little more:

| Crate | Licence | What it asks for |
| --- | --- | --- |
| `cssparser`, `dtoa-short` | MPL-2.0 | Their own files stay under it, and whoever gets a program with them is told where their source is. They are used unchanged: crates.io |
| `webpki-root-certs` | CDLA-Permissive-2.0 | Data, the Mozilla list of root certificates. The text of the licence goes along with the data |

None forbids use in an MIT program. Whoever passes on a built program owes these notices to its readers. An
archive of a release holds kunai's own licence so far and not yet those of the libraries.
The fonts in the app are under the SIL Open Font License (`crates/kunai-server/static/fonts/licenses.txt`).

## Upgrades

`cargo update`, then `scripts/verify.sh all`. The WebAssembly files change when a
crate in them does: `scripts/build-web.sh`, and commit what it wrote. They are the
same bytes on every machine with the same versions of Rust and clang (18), which CI checks.

**zstd is different.** What it writes is part of the format: a file that did not
change keeps its blocks only while the same text gives the same bytes. `zstd-safe`
and `zstd-sys` are pinned to one version in `Cargo.toml`, and a test compares what
they write with stored vectors. An upgrade that fails that test loses nothing that is
stored, and makes each pin's next version upload its files again: do it only for a
reason that is worth this, as a layout of its own ([protocol.md](protocol.md#compression)).
