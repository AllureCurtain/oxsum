-- Durable dispatch identity survives the HTTP response cache and financial recovery.
ALTER TABLE oxsum.request_operations ADD CONSTRAINT request_operations_customer_identity
    UNIQUE (organization_id, operation_id);
CREATE TABLE oxsum.task_submissions (
    operation_id uuid PRIMARY KEY,
    organization_id uuid NOT NULL,
    key_id uuid NOT NULL REFERENCES oxsum.api_keys(key_id),
    idempotency_key text,
    request_fingerprint text NOT NULL,
    discount_percent integer CHECK (discount_percent BETWEEN 0 AND 100),
    state text NOT NULL DEFAULT 'admitted'
        CHECK (state IN ('admitted','dispatched','accepted','refused','unknown')),
    attempt_id uuid UNIQUE REFERENCES oxsum.request_attempts(attempt_id),
    created_at timestamptz NOT NULL DEFAULT now(),
    FOREIGN KEY (organization_id,operation_id)
        REFERENCES oxsum.request_operations(organization_id,operation_id),
    CHECK (state NOT IN ('dispatched','accepted','unknown') OR attempt_id IS NOT NULL)
);
CREATE UNIQUE INDEX task_submissions_replay ON oxsum.task_submissions
    (organization_id,key_id,idempotency_key) WHERE idempotency_key IS NOT NULL AND state <> 'refused';
CREATE FUNCTION oxsum.task_submission_immutable() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'DELETE' THEN RAISE EXCEPTION 'task submissions cannot be deleted'; END IF;
    IF (NEW.operation_id,NEW.organization_id,NEW.key_id,NEW.idempotency_key,
        NEW.request_fingerprint,NEW.discount_percent,NEW.created_at)
        IS DISTINCT FROM
       (OLD.operation_id,OLD.organization_id,OLD.key_id,OLD.idempotency_key,
        OLD.request_fingerprint,OLD.discount_percent,OLD.created_at)
       OR (OLD.attempt_id IS NOT NULL AND NEW.attempt_id IS DISTINCT FROM OLD.attempt_id)
       OR NOT ((OLD.state='admitted' AND NEW.state IN ('dispatched','refused'))
            OR (OLD.state='dispatched' AND NEW.state IN ('accepted','refused','unknown'))) THEN
        RAISE EXCEPTION 'invalid task submission transition';
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER task_submission_immutable BEFORE UPDATE OR DELETE ON oxsum.task_submissions
    FOR EACH ROW EXECUTE FUNCTION oxsum.task_submission_immutable();
