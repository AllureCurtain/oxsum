# Development validation

> Historical evaluation evidence. The relay, Rig encoder and processor profiles
> described here are retired. See [current data-plane setup](../../docs/development.md#agentgateway-data-plane-conformance).

Executed on 2026-12-01, macOS arm64, against Agentgateway v1.8.0
(`131238ca603537775c76456586825f280f00a32f`). The official binary SHA256 was
`06e7baa793d07482e97e17baa225595b2f2880374ad28275d0955b2f84ece17b`.

- Nine real-process `operations::agentgateway` tests passed (nextest run
  `5bb8a249-f626-417f-95e9-2ec49f7d7e2d`). Each used a real relay process,
  deterministic local supplier and real PostgreSQL/Cala scratch database.
- All 35 existing `operations` tests passed with the shared fixture changes
  (nextest run `646124c2-7c75-41da-bd09-826bb3aca65d`).
- `scripts/fmt-check.sh` and strict `cargo clippy --locked -p oxsum-server
  --all-targets -- -D warnings` passed.
- The runner rejected an altered binary and a missing explicit `DATABASE_URL`.
  The standalone synthetic supplier returned both whole and SSE fixture responses.

Coverage includes ordinary and fragmented SSE success, raw usage/model/credential
preservation, committed admission before supplier execution, refused admission,
exact replay and changed-body refusal, unknown usage, 429/503 without retries,
upstream disconnect, cancellation after durable usage, proxy death, and whole/SSE
settlement failure followed by idempotent recovery. Closure checks assert the exact
charge, one usage row and no remaining hold. Successful terminal markers are
withheld on failed settlement.

The first refusal-matrix attempt revealed that oxsum's intentional 429 credential
cooldown prevented the subsequent 503 fixture from reaching the supplier. The
fixture now clears only its own credential cooldown between independent cases
and asserts one actual provider call per case. A changed-body expectation was
also corrected to the existing documented 422 `IDEMPOTENCY_MISMATCH` contract.
These were fixture corrections; no runtime billing behavior changed.

The tested topology is `client -> oxsum -> Agentgateway -> supplier`. It preserves
oxsum in the streaming path. No real paid provider, dynamic routing, protocol
conversion, full external billing connector, performance advantage or release
certification is claimed. Reproduce with the commands in [README](README.md).
