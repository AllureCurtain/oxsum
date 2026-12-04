-- Mutable operational state; no accounting or proof tables are changed.
ALTER TABLE oxsum.channel_credentials
    ADD COLUMN gateway_failures integer NOT NULL DEFAULT 0 CHECK (gateway_failures >= 0);
CREATE TABLE oxsum.gateway_probes (
    credential_id uuid NOT NULL REFERENCES oxsum.channel_credentials(credential_id) ON DELETE CASCADE,
    model text NOT NULL,
    state text NOT NULL CHECK (state IN ('healthy','quarantined','cooldown','backoff','unavailable')),
    status integer,
    latency_ms bigint NOT NULL CHECK (latency_ms >= 0),
    checked_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY (credential_id, model)
);
CREATE TABLE oxsum.gateway_alerts (
    credential_id uuid PRIMARY KEY REFERENCES oxsum.channel_credentials(credential_id) ON DELETE CASCADE,
    reason text NOT NULL CHECK (reason IN ('http_401','http_402','http_403')),
    observed_at timestamptz NOT NULL DEFAULT clock_timestamp()
);
