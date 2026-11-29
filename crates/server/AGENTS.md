# Backend conventions

Global rules live in the root AGENTS.md; this file only covers backend-specific content.

## Layers

```
crates/server/src/routes/     Routing, request deserialization. No business logic here;
                              one module per resource group (auth, org, keys, billing,
                              usage, log, webhooks, device, ops); mod.rs wires the router
                              and holds the helpers every module shares.
crates/server/src/admin/      The operator-token admin surface, split the same way
                              (channels, organizations, billing, statements, ops,
                              credentials); mod.rs wires the router, the require_admin
                              middleware and the shared helpers.
crates/server/src/auth.rs     Auth middleware
crates/server/src/error.rs    WalletError → HTTP error code mapping
crates/core/src/              Business logic (Wallet, Tenants, proofs)
crates/core/src/accounting/  Cala adapter, single financial commit and scoped reads
crates/core/src/financial_evidence/ Shared actual-effect records and Merkle history
```

## Conventions

- Request bodies are deserialized with serde; fields are camelCase throughout. Business rules (positive amounts, tenant id format, etc.) are validated in core, not re-checked in the route layer.
- Errors are uniformly mapped to the format defined in docs/api.md. Storage-layer error details go to tracing logs only and never appear in responses.
- SQL must bind values and use qualified shared table names. Cala uses one fixed trusted `public, pg_catalog` search path; no customer-dependent schema names.
- Every financial write carries a stable source identity. Event and transaction IDs bind deployment, Business, customer and generation; a bare idempotency key is never a global accounting identity. Evidence-only events have no engine transaction.
- Every endpoint has at least one integration test in `crates/server/tests/`.
- The posting date is always the server's current UTC date; client-supplied dates are not accepted.
