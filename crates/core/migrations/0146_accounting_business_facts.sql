-- Exact canonical business artifacts commit with their actual-effect evidence.
-- This table is an immutable proof input, never a balance or posting authority.
CREATE TABLE oxsum.financial_evidence_facts (
    business_id uuid NOT NULL,
    customer_id uuid NOT NULL,
    event_id uuid NOT NULL,
    version integer NOT NULL CHECK (version = 1),
    facts_json jsonb NOT NULL,
    digest bytea NOT NULL CHECK (octet_length(digest) = 32),
    PRIMARY KEY (business_id, customer_id, event_id),
    FOREIGN KEY (business_id, customer_id, event_id)
        REFERENCES oxsum.financial_evidence_records(business_id, customer_id, event_id)
);
CREATE TRIGGER financial_evidence_facts_immutable
    BEFORE UPDATE OR DELETE ON oxsum.financial_evidence_facts
    FOR EACH ROW EXECUTE FUNCTION oxsum.accounting_immutable();
