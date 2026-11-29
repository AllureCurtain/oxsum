-- A durable external dispatch fence. Network I/O never holds a SQL transaction.
ALTER TABLE oxsum.deposits ADD CONSTRAINT deposits_scoped_identity
    UNIQUE (organization_id, deposit_id);
CREATE TABLE oxsum.x402_settlement_attempts (
    business_id uuid NOT NULL,
    customer_id uuid NOT NULL,
    deposit_id uuid NOT NULL UNIQUE,
    attempt_id uuid NOT NULL UNIQUE,
    authorization_json jsonb NOT NULL,
    state text NOT NULL CHECK (state IN ('claimed','confirmed','refused','unknown')),
    transaction_hash text,
    reason text,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (business_id, customer_id, deposit_id),
    FOREIGN KEY (business_id, customer_id)
        REFERENCES oxsum.customer_profiles(business_id, organization_id),
    FOREIGN KEY (customer_id, deposit_id)
        REFERENCES oxsum.deposits(organization_id, deposit_id),
    CHECK ((state = 'confirmed') = (transaction_hash IS NOT NULL))
);
CREATE FUNCTION oxsum.x402_attempt_immutable() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'DELETE' THEN
        RAISE EXCEPTION 'external settlement attempts cannot be deleted';
    END IF;
    IF (NEW.business_id,NEW.customer_id,NEW.deposit_id,NEW.authorization_json,NEW.created_at)
        IS DISTINCT FROM
       (OLD.business_id,OLD.customer_id,OLD.deposit_id,OLD.authorization_json,OLD.created_at)
       OR OLD.state IN ('confirmed','unknown')
       OR (OLD.state = 'claimed' AND (NEW.attempt_id <> OLD.attempt_id OR NEW.state = 'claimed'))
       OR (OLD.state = 'refused' AND NEW.state <> 'claimed') THEN
        RAISE EXCEPTION 'invalid external settlement transition';
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER x402_attempt_immutable BEFORE UPDATE OR DELETE
    ON oxsum.x402_settlement_attempts FOR EACH ROW
    EXECUTE FUNCTION oxsum.x402_attempt_immutable();
