# QA Handoff Checklist — Agentgateway Dataplane Refactor

> Historical handoff: implementation through Phase 4, multi-cloud channels and
> the Solana Kit migration merged in PR #1312 on 2026-12-05. The original
> branch restrictions, pending checks and phase-specific limitations below
> describe that handoff, not the current main branch. Current acceptance and
> remaining external gates are recorded in the
> [operator execution checkpoint](../operator-launch/EXECUTION.md).

- **Branch:** `origin/refactor/agentgateway-dataplane`
- **Merge gate:** **Do NOT merge into `main`** until all QA checks below pass and sign-off is recorded.
- **Specification & Phase Evidence:**
  - [SPEC.md](SPEC.md)
  - [PHASE-1-REVIEW.md](PHASE-1-REVIEW.md)
  - [PHASE-2-TO-4-REVIEW.md](PHASE-2-TO-4-REVIEW.md)

---

## 1. Local Environment Setup (Kiri + Pinned Agentgateway)

1. Start the Kiri container runtime and PostgreSQL:
   ```sh
   kiri engine start
   /Users/yao/.kiri/bin/docker compose up -d
   ```
2. Install / verify the pinned Agentgateway **v1.8.0** executable:
   ```sh
   python3 scripts/agentgateway.py install
   ```
3. Run migrations before starting `oxsum`:
   ```sh
   DATABASE_URL=postgres://postgres:postgres@127.0.0.1:5432/oxsum \
     cargo run -p oxsum-server -- --migrate-only
   ```

---

## 2. Automated Verification Gates (Baseline Reproducibility)

Run from the `refactor/agentgateway-dataplane` worktree:

```sh
export DATABASE_URL=postgres://postgres:postgres@127.0.0.1:5432/oxsum
export DOCKER_HOST=unix:///Users/yao/.kiri/run/docker.sock
export OXSUM_CALA_TEST_CONTAINER=agentgateway-dataplane-postgres-1

scripts/fmt-check.sh
cargo clippy --workspace --all-targets -- -D warnings
cargo check -p oxsum-verify --target wasm32-unknown-unknown --features wasm
npm --prefix web run test:contract
python3 scripts/agentgateway.py test-config
python3 scripts/agentgateway.py test
```

---

## 3. QA End-to-End Acceptance Items

### A. Full Three-Container Linux Image Build & Boot (`deploy/`)
- [ ] Build the Linux `oxsum` image (`Dockerfile`) and `oxsum-agentgateway:v1.8.0` (`deploy/Dockerfile.agentgateway`) via `/Users/yao/.kiri/bin/docker`.
- [ ] Boot the full three-container stack (`deploy/docker-compose.core.yml` + `deploy/docker-compose.agentgateway.yml`) and verify `--migrate-only`, `--gateway-config-sync`, `/readyz`, and Agentgateway public port `:18080`.
- [ ] Verify `SIGTERM` graceful drain completes in-flight HTTP/ExtProc streams before exiting.

### B. Real-Browser UI & Localization (`web/`)
- [ ] Verify desktop and mobile (390 px) layouts in both English (`en`) and Simplified Chinese (`zh-CN`).
- [ ] Verify **Channels** operations view: active probes, manual connectivity/latency probe trigger, bad-key alerts (`http_401` / `http_402` / `http_403`), and credential reactivation clearing alerts.
- [ ] Verify **Media pricing** configuration controls and customer-visible pricing, routing/failover, and quota/spend-limit disclosures.
- [ ] Verify Agentgateway metrics health summary (`GET /api/v1/admin/gateway/health` or admin ops panel) shows aggregate metrics without leaking upstream labels or secrets.

### C. Protocol Matrix & Multimodal Boundaries
- [ ] Confirm the **18 supported whole + SSE combinations** pass end-to-end across OpenAI Chat, OpenAI Responses, Anthropic Messages, and Gemini (`streamGenerateContent?alt=sse`), including tool calls and `stream_options.include_usage` handling (non-stream Chat and Responses must NOT leak `stream_options`).
- [ ] Confirm the **6 unsupported cross-protocol combinations** refuse cleanly before upstream dispatch:
  - OpenAI Responses client -> Anthropic backend
  - Gemini client -> OpenAI or Anthropic backend
- [ ] Confirm multimodal image/document inputs and `/v1/images/generations` + `/v1/audio/transcriptions` compute conservative pre-call Holds, settle accurately to reported usage, and return `402` / `400` pre-dispatch when balance is insufficient or media pricing is missing.

### D. Financial & Operational Safety Invariants
- [ ] **Zero drift & zero open holds:** Verify Cala balances and holds after whole, SSE, truncated-stream, client-disconnect, and guardrail-blocked calls.
- [ ] **Failover & cooldown:** Trigger upstream `401`/`402`/`403` (verifies immediate credential quarantine + alert), `429` (verifies 60s cooldown), and `503` (verifies passive eviction without paid POST same-request replay; subsequent request routes to fallback channel and records actual `channel_id`).
- [ ] **Header & secret hygiene:** Confirm client responses never contain `x-oxsum-backend`, `x-oxsum-route`, `x-oxsum-route-seed`, `x-oxsum-admitted-routes`, `x-oxsum-processor-token`, or upstream API keys.
- [ ] **Zero-drop hot reload:** Modify channel/weight/model configuration while a multi-second SSE stream is active; verify the in-flight stream finishes cleanly while subsequent requests route to the updated target.

### E. Deployment Network Egress Isolation
- [ ] Verify Agentgateway egress firewall / container network policies block unintended access to private/internal metadata or LAN endpoints, as the retired oxsum DNS-pinning forwarder is no longer on the Agentgateway path.
