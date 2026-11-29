-- Experiment-owned tables; Cala migrations own all cala_* and job tables.
CREATE TABLE IF NOT EXISTS cf_customers (
 id UUID PRIMARY KEY, business UUID NOT NULL, journal UUID NOT NULL REFERENCES cala_journals(id),
 wallet UUID UNIQUE NOT NULL REFERENCES cala_accounts(id),
 funding UUID UNIQUE NOT NULL REFERENCES cala_accounts(id), revenue UUID UNIQUE NOT NULL REFERENCES cala_accounts(id),
 head TEXT NOT NULL DEFAULT '', sequence BIGINT NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS cf_operations (
 customer UUID NOT NULL REFERENCES cf_customers(id), key TEXT NOT NULL, id UUID UNIQUE NOT NULL,
 fingerprint TEXT NOT NULL, hold BIGINT NOT NULL CHECK (hold>=0), price BIGINT NOT NULL CHECK (price>=0),
 state TEXT NOT NULL CHECK (state IN ('admitted','dispatched','checkpoint','closed')),
 usage BIGINT CHECK (usage>=0), charge BIGINT CHECK (charge>=0), refunded BIGINT NOT NULL DEFAULT 0,
 lease_until TIMESTAMPTZ, request JSONB, created_at TIMESTAMPTZ NOT NULL DEFAULT now(), closed_at TIMESTAMPTZ,
 PRIMARY KEY (customer,key), CHECK (refunded>=0 AND refunded<=charge)
);
CREATE TABLE IF NOT EXISTS cf_usage (
 operation UUID PRIMARY KEY REFERENCES cf_operations(id), quantity BIGINT, charge BIGINT NOT NULL,
 kind TEXT NOT NULL, CHECK (charge>=0)
);
CREATE TABLE IF NOT EXISTS cf_evidence (
 customer UUID NOT NULL REFERENCES cf_customers(id), sequence BIGINT NOT NULL, operation UUID NOT NULL,
 hash TEXT UNIQUE NOT NULL, receipt JSONB NOT NULL, PRIMARY KEY(customer,sequence)
);
CREATE TABLE IF NOT EXISTS cf_refunds (
 customer UUID NOT NULL REFERENCES cf_customers(id), key TEXT NOT NULL, operation UUID NOT NULL REFERENCES cf_operations(id),
 amount BIGINT NOT NULL CHECK(amount>0), PRIMARY KEY(customer,key)
);
CREATE TABLE IF NOT EXISTS cf_outbox (
 id UUID PRIMARY KEY, operation UUID NOT NULL REFERENCES cf_operations(id), delivered_at TIMESTAMPTZ
);
-- An independently committed mock-provider receipt; never an accounting authority.
CREATE TABLE IF NOT EXISTS cf_provider_receipts (
 id BIGSERIAL PRIMARY KEY, operation UUID NOT NULL, quantity BIGINT NOT NULL, recorded_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE IF NOT EXISTS cf_api_keys (digest TEXT PRIMARY KEY, customer UUID NOT NULL REFERENCES cf_customers(id), slot INT NOT NULL);
