# Documentation index

Use this page to pick a document. Longer pages disagree with themselves in places; the rule below says which sentence wins.

| You want | Read |
| --- | --- |
| What oxsum is, in one sitting | [Product overview](product-page.md) |
| Who can do what, and how a call is billed | [Product behavior](product.md). The sections near the top, and any section marked shipped, are the current behavior. The historical scope note in that file is not a second spec. |
| Install an image | [Self-hosted install](self-hosted-install.md), then [upgrade and restore](self-hosted-upgrade.md) |
| Run a checkout | The repository [README](../README.md) ("process is up", then "become the owner") and [development](development.md) |
| Check a bill | [Verify your bill](verify-your-bill.md), then the boundary in [proofs](proofs.md) |
| Billing workflow delivery and external pilots | [Implementation evidence](billing-workflow-program.md) and [two-operator pilot protocol](roadmap/operator-launch/billing-workflow-pilots.md) |
| Remaining work during the merge hold | [Prioritized follow-up audit](roadmap/operator-launch/evidence/remaining-work-20261207.md) |
| See an interface | [API](api.md) and `crates/server/openapi.yaml`. Refusals are [unsupported](unsupported.md) |
| Embed gateway or metering | [Integrations](integrations.md) and `examples/` |
| Run Agentgateway with oxsum | [Current data plane](../examples/agentgateway/README.md) and [installation topology](self-hosted-install.md#source-build-quickstart-and-initial-owner-link) |
| Connect a provider and serve the first model | [Gateway model onboarding](gateway-model-onboarding.md) |
| Commercial-v2 backend delivery and local QA | [Closeout evidence](roadmap/operator-launch/evidence/commercial-v2-closeout.md) |
| Payments | [Rails](rails.md). A local fixture is not a live-money certification |
| Why a technical choice was made | [Decisions](decisions.md). The **Status** line on an entry wins. Superseded entries stay as history and are not current instructions |
| Cala integration scope and delivery evidence | [Cala program](cala-integration/README.md) and [P4 delivery report](cala-integration/p4-report.md); screening blocked, release not certified |
| Operator launch status | [Operator launch](roadmap/operator-launch/README.md). Screenshot and JSON captures are indexed in [EVIDENCE.md](roadmap/EVIDENCE.md) once that note is on the branch you have; the markdown conclusions are the part to read |
| Run an operator procedure | `runbooks/` — rehearsal and ops runbooks, e.g. [Solana mainnet rehearsal](runbooks/solana-mainnet-rehearsal.md) |
| Release gates | [Self-hosted release](self-hosted-release.md) |
| Solana deposit custody | [Solana multisig](self-hosted-solana-multisig.md) — receiving into a Squads v4 vault; refunds in [Solana top-up refunds](operator-solana-refunds.md) |
| Day-to-day UI | [User guide](user-guide.md) and [DESIGN.md](../DESIGN.md) |
| Security or support | [SECURITY.md](../SECURITY.md), [SUPPORT.md](../SUPPORT.md) |
| What is unfinished | [TODO.md](../TODO.md), one row per open issue |

`product-page.md` is the short overview. `product.md` is the long behavior specification. `decisions.md` is the decision record, not a second product spec.

## Directory map

| Path | What it is |
| --- | --- |
| `crates/core` | Domain: wallet, sale terms, ledger use, identity |
| `crates/server` | HTTP, the gateway, and the `oxsum` binary |
| `crates/verify` | Pure proof checks, shared with the browser. wasm32-clean |
| `crates/web` | Package `oxsum-web`. Server-rendered `/verify` and `/bill/{token}` only. Not the dashboard |
| `crates/integrations` | GitHub OAuth, Stripe, mail, and the other outbound clients |
| `crates/doubleentry` | Vendored ledger engine. Change it only under the rules in `AGENTS.md` |
| `web/` | React dashboard, built into the binary and served at `/app` |
| `demo/` | One isolated local script, `demo/demo.py`. Not the dashboard pictures |
| `examples/` | Maintained walkthroughs (scoped management, consumption, webhooks, the Solana rail, the offline verifier) |
| `deploy/` | Compose profiles for an image install |
| `docs/roadmap/` | Launch and release notes. Conclusions stay in markdown. Captures are not required reading |
| `docs/runbooks/` | Operator runbooks: rehearsals and procedures that move real money or real state |
| `TODO.md` | Open-issue index. `docs/history/TODO-log.md` is a frozen narrative, not a place to append |

- [Cala integration](cala-integration/README.md): fixed implementation contract, conversion/proof inventory, validation and operations.

- [Agentgateway historical phase evidence](roadmap/agentgateway-dataplane/PHASE-2-TO-4-REVIEW.md): implementation and review checkpoints before PR #1312 merged. Current operation is documented in [the data-plane guide](../examples/agentgateway/README.md).
