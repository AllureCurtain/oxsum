# Embedded application separate origins — 2026-12-08

Refs #1331, #744 and J18. Branch `fix/embedded-gateway-origin` started from
main `0bbf2f05` and was rebased onto `d2d470f7`.

The Python/SQLite consumer accepts separate management and inference origins.
Provisioning, checkout, notification reconciliation and proof reads stay on
management. Only the paid chat operation uses the inference transport, with its
bounded customer key. The application credential never crosses that transport.
The existing `--base-url` option remains a management alias; omitting the new
inference option retains an explicitly documented unified reverse-proxy setup.

Both origins and the application identity bind the store. Each durable operation
also records its destination before transmission. Changed origins or operation
inputs refuse, including after a lost response. Legacy stores upgrade only with
their original origin for both planes, preserving unresolved intent and attempts.

## Executed evidence

- Eleven Python application/checkout tests passed, including split credential
  routing, origin-change refusal, restart replay and legacy store migration.
- Six notification receiver tests passed.
- Ten standalone SDK scope/accounting cases passed from a clean packed consumer.
- The real-listener `embedded_application` integration passed using the production
  management router and a pinned Agentgateway process on different loopback
  ports. A direct paid POST to management returned 404. No forwarding middleware
  is attached in this acceptance fixture.
- Provisioning, pending-payment refusal, fixture fulfillment, a lost committed
  response, restart/replay, altered-input refusal and one 40-minor charge passed.
  The customer retained 999,960 available minor units and zero reserved units.
- Receipt and statement exports passed the installed SDK offline; nine altered
  scope/content/missing-trust cases were rejected. Signed notifications, archived
  state and revoked application authority also passed.

Run `scripts/check-embedded-application.sh` with the development PostgreSQL URL
and `OXSUM_AGENTGATEWAY_BIN` identifying the pinned executable. The fixture's
scratch database was dropped on completion. Pinned formatting and strict server
Clippy are the accompanying Rust gates.

## December 14 follow-up

The fixture now reserves the public, internal and stats ports together through
configuration validation. The focused listener test, strict server Clippy and
formatting passed. The application rejects empty or non-string customer key
references before recording or sending an inference request. Only an omitted
inference origin selects the unified proxy. All 12 application tests and six
receiver tests passed after these input checks.

After rebasing onto `f5f3db09`, a fresh-store test reproduced an invalid port
being retained before the first request. The shared parser now checks both
origins before opening SQLite. The app, checkout and notification commands each
refused nine invalid or changed configurations. The complete local listener
fixture passed again with 13 application tests, six notification tests, ten
packed SDK checks and nine offline rejection cases.

These are local source and real-process fixture results. Supplier responses and
payment events are synthetic. Current merged-image J18, independent review,
provider/PSP certification and final candidate gates remain separate.
