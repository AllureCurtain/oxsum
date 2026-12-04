-- Deployment protection policy. Customer entitlements remain financial-hook authority.
CREATE TABLE oxsum.gateway_config_policy (
    business_id uuid PRIMARY KEY DEFAULT oxsum.default_business_id()
        REFERENCES oxsum.businesses(business_id),
    consecutive_failures integer NOT NULL DEFAULT 3 CHECK (consecutive_failures BETWEEN 1 AND 100),
    eviction_seconds integer NOT NULL DEFAULT 30 CHECK (eviction_seconds BETWEEN 1 AND 3600),
    requests_per_minute bigint CHECK (requests_per_minute BETWEEN 1 AND 4294967295),
    tokens_per_minute bigint CHECK (tokens_per_minute BETWEEN 1 AND 4294967295)
);

-- PostgreSQL delivers NOTIFY only after COMMIT. Payloads contain no identifiers or secrets.
-- Reconciliation also polls, covering reconnects and expiring credential cooldowns.
CREATE FUNCTION oxsum.notify_gateway_config() RETURNS trigger AS $notify$
BEGIN
    PERFORM pg_notify('oxsum_gateway_config', 'changed');
    RETURN NULL;
END;
$notify$ LANGUAGE plpgsql;

CREATE TRIGGER gateway_channels_changed AFTER INSERT OR UPDATE OR DELETE
    ON oxsum.channels FOR EACH STATEMENT EXECUTE FUNCTION oxsum.notify_gateway_config();
CREATE TRIGGER gateway_credentials_changed
    AFTER INSERT OR DELETE OR UPDATE OF api_key_sealed, position, status, cooldown_until
    ON oxsum.channel_credentials FOR EACH STATEMENT EXECUTE FUNCTION oxsum.notify_gateway_config();
CREATE TRIGGER gateway_aliases_changed AFTER INSERT OR UPDATE OR DELETE
    ON oxsum.model_aliases FOR EACH STATEMENT EXECUTE FUNCTION oxsum.notify_gateway_config();
CREATE TRIGGER gateway_prices_changed AFTER INSERT
    ON oxsum.channel_prices FOR EACH STATEMENT EXECUTE FUNCTION oxsum.notify_gateway_config();
CREATE TRIGGER gateway_fallbacks_changed AFTER INSERT OR UPDATE OR DELETE
    ON oxsum.model_fallbacks FOR EACH STATEMENT EXECUTE FUNCTION oxsum.notify_gateway_config();
CREATE TRIGGER gateway_limits_changed AFTER INSERT OR UPDATE OR DELETE
    ON oxsum.gateway_config_policy FOR EACH STATEMENT EXECUTE FUNCTION oxsum.notify_gateway_config();
