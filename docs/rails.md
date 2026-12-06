# Payment rail evidence

This matrix distinguishes implemented adapters from exercised infrastructure.
A successful fixture establishes the tested state transitions and conservation;
it does not establish an actual payment, current credential access or readiness
of another deployment. Historical observations retain their original date and
scope. A new candidate needs its own acceptance evidence.

## Evidence tiers

| Tier | Meaning |
| --- | --- |
| Software fixture | Rust/HTTP/database tests with explicit local provider stubs and signed fixture events |
| Local switch fixture | An actual self-hosted switch with a dummy connector; signing or posting a fixture callback is not automatic PSP delivery |
| Provider sandbox | A real processor test account completes checkout, automatic authenticated callback, fulfillment and applicable refund/reconciliation |
| Live payment | An authorized payment moves real money through the configured deployment; testnet and seeded balances do not qualify |

A rail may have passed one operation while another remains unperformed. Record
source SHA, artifact identity, configuration version, operation IDs and exact
amounts for each observation; never record secret credentials or card data.

## Current software and historical evidence

| Rail | Software scope | Retained external evidence and limits |
| --- | --- | --- |
| Manual receipt | Staff/deployment-authorized receipt, unique reference, idempotent fulfillment and ledger correction; customer self-credit is retired | Local tests prove the software. The staff member's out-of-band receipt verification remains necessary; fixtures do not prove a bank transfer |
| Redemption | Minted instrument, hashed redemption secret, one-time credit and concurrency checks | Seed redemption is a local fixture, not a live-money certification. Distinguish promotional grants from purchased funds |
| Stripe | Compatibility deposit checkout and purpose-specific order adapter, versioned signed intake; order refund adapter; compatibility deposit-refund recovery (`v1/refunds` + `refund.updated`/`charge.refund.updated` event settlement) | The deposit capture→webhook→credit leg is live-verified on test mode 2026-11-11 ([evidence](roadmap/operator-launch/evidence/stripe-sandbox.md)): a real Checkout session cleared, `checkout.session.completed` signed and credited. Deposit-refund recovery (#1047) is stub-certified — a reversed stripe deposit resolves `cs_…`→`pi_…`, mints a `re_…` under `Idempotency-Key`, and settles on a signed `refund.updated`; no live Stripe refund has been exercised. The order-refund adapter resolves the same `cs_…`→`pi_…` before issuing `v1/refunds` (stub-certified), so no arm passes a session id where Stripe expects the intent |
| Airwallex | Payment intent/checkout adapter and versioned signed intake; order refund adapter; compatibility deposit-refund recovery (`refunds/create` + `refund.settled`/`refund.failed` event settlement) | The 2026-10-25 notes (#377) recorded API/webhook work. The later [T31 follow-up](roadmap/self-hosted-v1/evidence/T31-followup.md) records credential login failure (403). Historical notes do not certify the current account, browser checkout or candidate. Transport note: `api-demo.airwallex.com`'s TLS 1.3 answers are unreadable by rustls, so `ProviderHttp` caps **that destination** at TLS 1.2 (#1040) — env-rail and merchant-scoped calls to it both work; `api.airwallex.com` keeps TLS 1.3. The deposit-refund recovery path (#1041) is stub-certified only — no live Airwallex refund has been exercised |
| Hyperswitch (**maintenance freeze**) | Unified Checkout/payment and refund adapters, versioned callbacks, order fulfillment; distinct compatibility deposit reversal path | #320/#360 contain earlier manual observations. The old disposable switch data is lost. The fresh pinned local-switch work is [#757](https://github.com/AllureCurtain/oxsum/issues/757), using a dummy connector. Genuine PSP credentials, SDK browser completion and automatic callback certification must be recorded separately. **Deployment status**: not mounted on the live deployment — it needs a self-hosted six-service switch and its only distinct value is multi-PSP orchestration, so it is deferred until a second processor is actually needed (feasibility on the `82.*` host: disk fits after cleanup, the 3.6 GiB host RAM does not — see #1048) |
| Creem / Dodo / EPay | Versioned merchant checkout, exact amount binding and signed event inbox | Software fixtures only; provider account, product, payment-method and automatic callback acceptance remain deployment-specific |
| NOWPayments | Hosted crypto invoices and authenticated final-payment handling; partial payments stay in review | Software fixtures only; multi-currency selection is not an enforced whitelist |
| Solana | Existing on-chain top-ups with simplified USDC configuration | Simple mode retains finality/custody checks; see [Solana runbook](runbooks/solana-mainnet-rehearsal.md) for separately scoped evidence |
| Direct EVM (`crypto-evm`) | Watch-only HD addresses, token receipt verification, confirmation thresholds, exception/CSV reads | RPC/HTTP fixtures only; no withdrawal signing or live-chain acceptance in this closeout |
| x402 | V1 exact-scheme verification/settlement through a facilitator and compatibility deposit path | On 2026-10-25, Base Sepolia transaction [0xe25f9c…4038](https://sepolia.basescan.org/tx/0xe25f9c399dbb2f620d236246ac382b8d7cf9760bc6ec4d184442a7bff0cc4038) was recorded under #372. This is historical testnet evidence, not live money or current-candidate certification |

The current T31 record and the
[release checklist](roadmap/self-hosted-v1/RELEASE-CHECKLIST.md) take precedence
over an older blanket “verified” label. No genuine PSP or live-payment
certification is claimed by this closeout; the dated Stripe sandbox evidence
above remains separate. Model-provider certification is separate from payment certification.

## Refunds, disputes and migration boundaries

Purpose-specific orders use `/api/v1/orders` and the staff refund workflow.
Compatibility deposit endpoints use `/api/v1/topups/{rail}` and the deployment
admin reversal path. Their implementations and callback vocabularies differ:
a purpose-order refund adapter existing for Stripe or Airwallex does not mean
legacy deposits automatically issue the same refund.

The compatibility reversal books a local correction for supported deposits;
its Hyperswitch and Airwallex arms also attempt the external refund. A null
provider refund status means no external refund was attempted, not that money
was returned.
Unknown outcomes require reconciliation. The retry defects found during fresh
switch testing are tracked in [#760](https://github.com/AllureCurtain/oxsum/issues/760)
and [#763](https://github.com/AllureCurtain/oxsum/issues/763); consult the installed
revision before enabling recovery against a real processor.

Only event kinds explicitly normalized by the rail can drive a dispute or
refund transition. Do not infer a complete processor dispute lifecycle from a
successful payment callback. See [integration contracts](integrations.md) and
[OpenAPI](../crates/server/openapi.yaml) for the accepted vocabulary.

## Prepare a genuine sandbox acceptance

| Rail | Required input and exercise |
| --- | --- |
| Stripe | Processor test-account key, exact merchant identity/mode and signing secret; complete hosted checkout, automatic callback, duplicate handling and refund with the processor's test instructions |
| Airwallex | Usable sandbox client/key pair, matching signing secret and supported checkout integration; authenticate first, then exercise actual payment and callback rather than synthesizing success |
| Hyperswitch | Pinned switch/SDK, durable fresh merchant/profile/key records, HTTPS SDK backend and callback topology, and an actual PSP test connector credential. The `paypal_test` dummy connector is a local fixture |
| x402 | Supported testnet/facilitator, matching asset/recipient and funded test wallet; record the actual transaction and callback/settlement outcome as testnet evidence |

Configure merchant credentials through the supported owner or explicit bootstrap
interface; preserve versions needed by late callbacks. A configured merchant, a
reachable URL or a returned client secret is not completed checkout. The Rust
suites deliberately start local stubs: changing a credential does not turn them
into a safe real-provider harness. Use a dedicated isolated exercise, exact
amount bounds and the provider's test instruments. Live money and public
publication are outside the current execution authorization.

## Commercial-v2 merchant configuration

Creem, Dodo, EPay and NOWPayments use purpose-specific `/api/v1/orders`, immutable
merchant versions and the same durable event inbox as Stripe/Airwallex. They do
not add legacy `/topups/creem`, `/topups/dodo`, `/topups/epay` or
`/topups/nowpayments` endpoints. Create a merchant, enable it, select its checkout
route, then open the order from a customer session. A configured merchant is not
an enabled route. Rotating a version preserves old signing contexts for late
callbacks; environment bootstrap runs once and does not overwrite saved versions.

| Rail | Version configuration and implemented boundary |
| --- | --- |
| Creem | `apiKey`, `webhookSecret`, `railOptions.productId` (or `defaultProductId`); `productMap` can map the display-minor amount string or currency to a product. The adapter sends one product unit; configure a matching provider product. `dynamicAmount: true` sends amount/currency only when the provider product supports it. Raw-byte `creem-signature` HMAC-SHA256 verifies checkout/refund/dispute events. |
| Dodo | `apiKey`, Standard Webhooks `webhookSecret`, `railOptions.productId` (or `defaultProductId`); optional `allowedPaymentMethods` and `billingCurrency`. The checkout sends a one-item product cart. Signed delivery requires `webhook-id`, `webhook-timestamp` within 300 seconds, and a matching `webhook-signature`. Configure products and payment methods actually supported by the merchant account. |
| EPay | Explicit opt-in: `apiUrl`, `clientId` (pid), `apiKey` and `webhookSecret` (gateway key). `railOptions.submitMode` is `mapi` or `submit`; `allowedChannels` selects the gateway channels. MD5-signed nonempty parameters, pid, trade reference and exact amount are checked. `verifyByQuery` defaults to true and checks the remote order; transport failure is retryable. Compatible protocol support does not certify a particular aggregator. |
| Stripe | `railOptions.paymentMethodMode`: `automatic` (default), `cardOnly`, or `explicit`; `paymentMethodTypes` is used for explicit one-time Checkout methods. Availability of Alipay/WeChat Pay depends on the actual Stripe account and currency. Order refunds resolve Checkout sessions to payment intents before submitting a refund. |
| NOWPayments | `apiKey`, IPN `webhookSecret`, and optional `railOptions.payCurrencyWhitelist`. A single configured currency is sent as `pay_currency`; multiple entries currently leave currency choice to the hosted invoice and are **not an enforced whitelist**. Invoice checkout and recursively sorted-JSON HMAC-SHA512 IPNs are implemented. Only `finished` with positive, complete payment amounts may credit; `confirmed` is ignored, and `partially_paid` or an underpaid `finished` moves the order to review without full credit. |

`config.minOrderMinor` is a **top-level merchant-version field**, in the order's
**display-currency minor units**: for USD, `1000` means $10.00. It is not a
wallet-credit amount and not an option nested inside `railOptions`. Wallet and
redemption `amountMinor` use `1 credit = 1,000,000` instead. A provider's product
price, charged currency and amount must exactly match the pinned order. Visiting
a return URL never establishes payment. Do not infer merchant eligibility,
provider fees or tax treatment from adapter availability.

Versioned callbacks use `/api/v1/webhooks/merchants/{merchantId}/versions/{versionId}`;
EPay appends `/epay` and accepts GET or form POST. Environment callbacks are
`/api/v1/webhooks/{creem|dodo|epay|nowpayments}`. The EPay query check must remain
enabled unless the operator explicitly accepts the different trust boundary.
Use the redacted merchant event inbox to inspect `pending`, `rejected`, `ignored`
and `applied` outcomes. A signed callback can be rejected for an amount, currency
or binding mismatch. Retrying an identical event cannot credit twice; reusing
its ID with different content conflicts.

NOWPayments reads payment decimals from raw JSON. Missing/invalid/nonpositive
amounts, scientific notation and nonzero digits beyond the 12th fractional place are
refused, rather than rounded into a successful payment. Correct the provider
configuration or investigate the signed delivery; do not manually mark an order
paid to bypass validation. Inbound refund event normalization does not imply
an outbound refund API for every new provider; check the supported refund
adapter before promising an automatic refund.

## Direct blockchain deposits

### Solana simple mode

`OXSUM_SOLANA_SIMPLE_MODE=1` supplies USDC-only, finalized-commitment and embedded
screening defaults. Set the RPC URL(s) and `OXSUM_SOLANA_PAY_TO`; no static SOL
rate is needed for USDC. Mainnet still requires the existing custody choice:
a verified Squads vault, or explicit `OXSUM_SOLANA_ALLOW_HOT_WALLET=1` for an
operator-managed wallet. Explicit asset/oracle configuration continues to use
the established Solana checks. Simple mode does not certify an RPC endpoint,
current sanctions data or a real transfer.

### Non-custodial EVM (`crypto-evm`)

The server holds only a watch-only `OXSUM_EVM_XPUB` (`xpub`/`tpub`); private
extended keys are refused. Back up the corresponding wallet and database and
verify the `0/{index}` derivation against your wallet before funding. Each
intent allocates a unique address per chain; the server cannot sign withdrawals,
sweep balances or automatically refund EVM deposits. Changing the xpub is not
a supported way to rotate outstanding deposit addresses.

Configure `OXSUM_EVM_CHAINS`, `OXSUM_EVM_ASSETS`, the chain RPC pools and an
explicit `OXSUM_EVM_SANCTIONS_ENABLED` choice. Built-in chains are Base,
Arbitrum, Polygon, Optimism, BSC and Ethereum. USDC/USDT availability follows
the token table; a chain without a built-in asset needs an explicit validated
token configuration. Boot checks `eth_chainId` and each token's `decimals()`;
BSC's configured tokens use 18 decimals while most other configured tokens
use 6. The chosen confirmation threshold, contract and precision are pinned
on the intent. Screening uses the bundled EVM address list, optional replacement
list and optional external screening key; list freshness remains operational work.

`POST /api/v1/topups/evm` opens an intent and returns its chain, asset, exact
base units, recipient and expiry. Send the **same token on the same chain** to
that address. Confirmation or the background poller verifies the receipt,
transfer log, threshold, timestamp, amount and payer screening before one Cala
credit. A unique `(chainId, txHash, logIndex)` reference prevents transfer reuse.
Stablecoins use fixed USD parity in this implementation; there is no depeg oracle.
Network gas, RPC and wallet operations remain the operator/customer's costs.

| Deposit state | Effect and operator follow-up |
| --- | --- |
| `pending` | No credit until verification and enough confirmations; inspect `currentConfirmations` and `minConfirmations`. |
| `credited` | Exactly the opened amount credited once. |
| `underpaid` | No full credit; the observed transfer is queued for review. Separate partial transfers are not accumulated into one successful intent. |
| `overpaid` | Only the opened amount credited; excess remains an exception for reconciliation. |
| `late` | Transfer landed after expiry; no automatic credit. |
| `flagged` | Screening held the deposit; no automatic credit. |
| `expired` | Background polling includes recently expired intents for 24 hours; an on-time transfer reaching finality late can be rescued. This is not a guarantee of replaying every block after a prolonged outage. |

RPC scans are bounded to 2,000-block windows. After a long outage or a missed
scan, reconcile independently and supply the transaction hash to the confirm
endpoint for an owned intent when appropriate. The Business exception and CSV
endpoints provide inspection, not an EVM signing/refund workflow. NOWPayments
orders use the merchant inbox/order review path instead of this direct-deposit
queue. x402 remains the separate facilitator-based machine-payment path.

## Hyperswitch maintenance status

Hyperswitch is frozen for new commercial-v2 feature work and excluded from the
recommended quickstart. Its adapters, retained signing versions, historical
orders and recovery paths remain available for existing installations. This
policy does not delete records, disable an installed switch or certify its PSPs.
