# Upstream difference

`obix/` is the crates.io obix 0.21.1 source distribution, upstream identity in
`.cargo_vcs_info.json`. `upstream-sha256.json` records every original file digest.
Only `src/lib.rs` differs: three prefixed lines explain and set
`#![recursion_limit = "256"]`. Rust 1.99.1 release optimization exceeds the
crate's default 128-level type-layout recursion in two joinable subscription
futures. Both unmodified 0.21.1 and Cala release-lock 0.21.0 reproduce this.
Debug builds pass. Failure logs are under the experiment report's evidence.

No SQL, transaction ordering, hook behavior or bookkeeping logic changes. Keep
upstream source/tests/license intact; `.cargo-ok` is a local registry sentinel
and omitted. Formatting must not rewrite this directory. Maintenance burden:
carry/revalidate this attribute on every obix/Rust upgrade; remove once upstream
raises the limit or fixes the nested future layout. This is a build workaround,
not evidence of semantic equivalence from executing every upstream test.
The experiment reruns its real PostgreSQL gates against the patched build.
