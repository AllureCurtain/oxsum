-- Analytics composite indexes, public model catalog toggle, and
-- business-scoped redemption batch metadata.
-- No ledger or immutable accounting tables are modified.

CREATE INDEX usage_records_settled_status
    ON oxsum.usage_records (settled_at DESC, status);
CREATE INDEX usage_records_model_settled
    ON oxsum.usage_records (model, settled_at DESC);
CREATE INDEX usage_records_channel_settled
    ON oxsum.usage_records (channel, settled_at DESC);
CREATE INDEX request_operations_created_state
    ON oxsum.request_operations (created_at DESC, state);
CREATE INDEX payment_orders_business_status_paid
    ON oxsum.payment_orders (business_id, status, paid_at DESC);

ALTER TABLE oxsum.businesses
    ADD COLUMN public_catalog_enabled boolean NOT NULL DEFAULT false;

CREATE TABLE oxsum.redemption_code_batches (
    batch_id     uuid PRIMARY KEY,
    business_id  uuid NOT NULL REFERENCES oxsum.businesses(business_id) ON DELETE RESTRICT,
    mutation_id  uuid NOT NULL UNIQUE REFERENCES oxsum.business_mutations(mutation_id) ON DELETE RESTRICT,
    label        text,
    code_count   bigint NOT NULL CHECK (code_count > 0),
    amount_minor bigint NOT NULL CHECK (amount_minor > 0),
    expires_at   timestamptz,
    created_by   uuid NOT NULL REFERENCES oxsum.users(user_id) ON DELETE RESTRICT,
    created_at   timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX redemption_code_batches_business_created
    ON oxsum.redemption_code_batches (business_id, created_at DESC);
