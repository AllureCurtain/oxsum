-- Cala P1 foundation, not a deployable accounting switch. The runtime row is
-- populated only by the isolated candidate initializer after official engine
-- migrations and template validation. No legacy database is converted here.
CREATE TABLE oxsum.accounting_runtime (
    business_id uuid PRIMARY KEY REFERENCES oxsum.businesses(business_id),
    deployment_id uuid NOT NULL,
    generation bigint NOT NULL CHECK (generation > 0),
    journal_id uuid NOT NULL UNIQUE,
    engine_version text NOT NULL CHECK (engine_version = 'cala/0.37.0'),
    layout_version integer NOT NULL CHECK (layout_version = 1),
    binary_generation integer NOT NULL CHECK (binary_generation = 1),
    unit text NOT NULL CHECK (unit = 'OXSUM_CREDIT_MINOR'),
    readiness text NOT NULL CHECK (readiness IN ('initializing', 'ready', 'closed')),
    UNIQUE (business_id, deployment_id, generation),
    UNIQUE (business_id, journal_id)
);

CREATE TABLE oxsum.accounting_accounts (
    business_id uuid NOT NULL,
    customer_id uuid NOT NULL,
    purpose text NOT NULL CHECK (purpose IN (
        'Liabilities:Wallet', 'Equity:Bonus', 'Equity:Promo', 'Equity:PromoExpiry',
        'Liabilities:CreditLine', 'Assets:CreditFacility', 'Assets:Cash',
        'Income:Usage', 'Equity:Adjustments', 'Assets:Receivables',
        'Income:PlanFees', 'Income:Discounts', 'Liabilities:UnearnedPlanFees',
        'Liabilities:RefundPayable')),
    unit text NOT NULL CHECK (unit = 'OXSUM_CREDIT_MINOR'),
    account_id uuid NOT NULL UNIQUE,
    journal_id uuid NOT NULL,
    owner_kind text NOT NULL CHECK (owner_kind IN ('business', 'customer')),
    normal_balance text NOT NULL CHECK (normal_balance IN ('debit', 'credit')),
    CHECK (owner_kind = CASE WHEN purpose IN ('Liabilities:Wallet', 'Equity:Bonus',
        'Equity:Promo', 'Liabilities:CreditLine') THEN 'customer' ELSE 'business' END),
    CHECK (normal_balance = CASE WHEN purpose IN ('Assets:Cash',
        'Assets:CreditFacility', 'Assets:Receivables') THEN 'debit' ELSE 'credit' END),
    PRIMARY KEY (business_id, customer_id, purpose, unit),
    UNIQUE (business_id, customer_id, account_id),
    FOREIGN KEY (business_id, customer_id)
        REFERENCES oxsum.customer_profiles(business_id, organization_id),
    FOREIGN KEY (business_id, journal_id)
        REFERENCES oxsum.accounting_runtime(business_id, journal_id)
);

CREATE TABLE oxsum.accounting_effects (
    business_id uuid NOT NULL,
    customer_id uuid NOT NULL,
    effect_id uuid NOT NULL UNIQUE,
    source_kind text NOT NULL CHECK (source_kind <> ''),
    source_id uuid NOT NULL,
    action text NOT NULL CHECK (action <> ''),
    revision bigint NOT NULL CHECK (revision >= 0),
    fingerprint bytea NOT NULL CHECK (octet_length(fingerprint) = 32),
    template_code text NOT NULL CHECK (template_code <> ''),
    template_digest bytea NOT NULL CHECK (octet_length(template_digest) = 32),
    transaction_id uuid NOT NULL UNIQUE,
    journal_id uuid NOT NULL,
    booking_date date NOT NULL,
    recorded_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (business_id, customer_id, source_kind, source_id, action, revision),
    UNIQUE (business_id, customer_id, effect_id),
    FOREIGN KEY (business_id, customer_id)
        REFERENCES oxsum.customer_profiles(business_id, organization_id),
    FOREIGN KEY (business_id, journal_id)
        REFERENCES oxsum.accounting_runtime(business_id, journal_id)
);

CREATE TABLE oxsum.accounting_effect_entries (
    business_id uuid NOT NULL,
    customer_id uuid NOT NULL,
    effect_id uuid NOT NULL,
    entry_id uuid NOT NULL UNIQUE,
    ordinal integer NOT NULL CHECK (ordinal > 0),
    account_id uuid NOT NULL,
    PRIMARY KEY (business_id, customer_id, effect_id, ordinal),
    FOREIGN KEY (business_id, customer_id, effect_id)
        REFERENCES oxsum.accounting_effects(business_id, customer_id, effect_id),
    FOREIGN KEY (business_id, customer_id, account_id)
        REFERENCES oxsum.accounting_accounts(business_id, customer_id, account_id)
);

CREATE TABLE oxsum.financial_evidence_streams (
    business_id uuid NOT NULL,
    customer_id uuid NOT NULL,
    stream_id uuid NOT NULL UNIQUE,
    deployment_id uuid NOT NULL,
    protocol_version integer NOT NULL CHECK (protocol_version = 1),
    generation bigint NOT NULL CHECK (generation > 0),
    origin text NOT NULL UNIQUE,
    size bigint NOT NULL DEFAULT 0 CHECK (size >= 0),
    root bytea NOT NULL CHECK (octet_length(root) = 32),
    frontier bytea NOT NULL,
    closed_through date,
    PRIMARY KEY (business_id, customer_id, protocol_version, generation),
    UNIQUE (business_id, customer_id, stream_id),
    FOREIGN KEY (business_id, customer_id)
        REFERENCES oxsum.customer_profiles(business_id, organization_id),
    FOREIGN KEY (business_id, deployment_id, generation)
        REFERENCES oxsum.accounting_runtime(business_id, deployment_id, generation)
);

CREATE TABLE oxsum.financial_evidence_records (
    business_id uuid NOT NULL,
    customer_id uuid NOT NULL,
    stream_id uuid NOT NULL,
    position bigint NOT NULL CHECK (position >= 0),
    event_id uuid NOT NULL UNIQUE,
    source_kind text NOT NULL,
    source_id uuid NOT NULL,
    action text NOT NULL,
    revision bigint NOT NULL CHECK (revision >= 0),
    canonical_record bytea NOT NULL,
    record_json jsonb NOT NULL,
    digest bytea NOT NULL CHECK (octet_length(digest) = 32),
    PRIMARY KEY (stream_id, position),
    UNIQUE (business_id, customer_id, event_id),
    UNIQUE (business_id, customer_id, source_kind, source_id, action, revision),
    FOREIGN KEY (business_id, customer_id, stream_id)
        REFERENCES oxsum.financial_evidence_streams(business_id, customer_id, stream_id)
);

-- An event can contain several actual transactions; an evidence-only event has
-- no rows here. Composite keys prohibit foreign customer effects in a record.
CREATE TABLE oxsum.financial_evidence_effects (
    business_id uuid NOT NULL,
    customer_id uuid NOT NULL,
    event_id uuid NOT NULL,
    effect_id uuid NOT NULL UNIQUE,
    ordinal integer NOT NULL CHECK (ordinal >= 0),
    PRIMARY KEY (business_id, customer_id, event_id, ordinal),
    FOREIGN KEY (business_id, customer_id, event_id)
        REFERENCES oxsum.financial_evidence_records(business_id, customer_id, event_id),
    FOREIGN KEY (business_id, customer_id, effect_id)
        REFERENCES oxsum.accounting_effects(business_id, customer_id, effect_id)
);

CREATE TABLE oxsum.financial_evidence_nodes (
    stream_id uuid NOT NULL REFERENCES oxsum.financial_evidence_streams(stream_id),
    node_index bigint NOT NULL CHECK (node_index >= 0),
    digest bytea NOT NULL CHECK (octet_length(digest) = 32),
    PRIMARY KEY (stream_id, node_index)
);

CREATE TABLE oxsum.financial_period_seals (
    business_id uuid NOT NULL,
    customer_id uuid NOT NULL,
    stream_id uuid NOT NULL,
    starts_on date NOT NULL,
    ends_on date NOT NULL CHECK (ends_on >= starts_on),
    prefix_size bigint NOT NULL CHECK (prefix_size >= 0),
    prefix_root bytea NOT NULL CHECK (octet_length(prefix_root) = 32),
    checkpoint bytea NOT NULL,
    event_id uuid NOT NULL UNIQUE,
    PRIMARY KEY (stream_id, starts_on),
    FOREIGN KEY (business_id, customer_id, stream_id)
        REFERENCES oxsum.financial_evidence_streams(business_id, customer_id, stream_id),
    FOREIGN KEY (business_id, customer_id, event_id)
        REFERENCES oxsum.financial_evidence_records(business_id, customer_id, event_id)
);

CREATE FUNCTION oxsum.accounting_immutable() RETURNS trigger AS $body$
BEGIN
    RAISE EXCEPTION 'accounting identity and evidence are immutable';
END;
$body$ LANGUAGE plpgsql;

CREATE TRIGGER accounting_accounts_immutable BEFORE UPDATE OR DELETE ON oxsum.accounting_accounts
    FOR EACH ROW EXECUTE FUNCTION oxsum.accounting_immutable();
CREATE TRIGGER accounting_effects_immutable BEFORE UPDATE OR DELETE ON oxsum.accounting_effects
    FOR EACH ROW EXECUTE FUNCTION oxsum.accounting_immutable();
CREATE TRIGGER accounting_effect_entries_immutable BEFORE UPDATE OR DELETE ON oxsum.accounting_effect_entries
    FOR EACH ROW EXECUTE FUNCTION oxsum.accounting_immutable();
CREATE TRIGGER financial_evidence_records_immutable BEFORE UPDATE OR DELETE ON oxsum.financial_evidence_records
    FOR EACH ROW EXECUTE FUNCTION oxsum.accounting_immutable();
CREATE TRIGGER financial_evidence_effects_immutable BEFORE UPDATE OR DELETE ON oxsum.financial_evidence_effects
    FOR EACH ROW EXECUTE FUNCTION oxsum.accounting_immutable();
CREATE TRIGGER financial_evidence_nodes_immutable BEFORE UPDATE OR DELETE ON oxsum.financial_evidence_nodes
    FOR EACH ROW EXECUTE FUNCTION oxsum.accounting_immutable();
CREATE TRIGGER financial_period_seals_immutable BEFORE UPDATE OR DELETE ON oxsum.financial_period_seals
    FOR EACH ROW EXECUTE FUNCTION oxsum.accounting_immutable();

CREATE FUNCTION oxsum.financial_seal_boundary() RETURNS trigger AS $body$
DECLARE
    previous date;
    current_size bigint;
BEGIN
    -- All seal callers take the customer financial guard first. This row lock
    -- also makes overlap enforcement independent of a caller's SELECT timing.
    SELECT closed_through, size INTO previous, current_size
        FROM oxsum.financial_evidence_streams WHERE stream_id = NEW.stream_id FOR UPDATE;
    IF (previous IS NOT NULL AND NEW.starts_on <= previous) OR NEW.prefix_size <> current_size - 1 THEN
        RAISE EXCEPTION 'invalid closed financial boundary';
    END IF;
    IF NOT EXISTS (SELECT 1 FROM oxsum.financial_evidence_records
        WHERE stream_id = NEW.stream_id AND position = NEW.prefix_size AND event_id = NEW.event_id
            AND record_json->>'eventKind' = 'periodSeal') THEN
        RAISE EXCEPTION 'seal marker does not immediately follow covered prefix';
    END IF;
    UPDATE oxsum.financial_evidence_streams SET closed_through = NEW.ends_on WHERE stream_id = NEW.stream_id;
    RETURN NEW;
END;
$body$ LANGUAGE plpgsql;
CREATE TRIGGER financial_seal_boundary BEFORE INSERT ON oxsum.financial_period_seals
    FOR EACH ROW EXECUTE FUNCTION oxsum.financial_seal_boundary();

-- Stream identity never changes when its append-only frontier advances.
CREATE FUNCTION oxsum.financial_stream_identity() RETURNS trigger AS $body$
BEGIN
    IF TG_OP = 'DELETE' OR ROW(NEW.business_id,NEW.customer_id,NEW.stream_id,
        NEW.deployment_id,NEW.protocol_version,NEW.generation,NEW.origin)
        IS DISTINCT FROM ROW(OLD.business_id,OLD.customer_id,OLD.stream_id,
        OLD.deployment_id,OLD.protocol_version,OLD.generation,OLD.origin) THEN
        RAISE EXCEPTION 'financial stream identity is immutable';
    END IF;
    IF NEW.size < OLD.size OR (OLD.closed_through IS NOT NULL AND
        (NEW.closed_through IS NULL OR NEW.closed_through < OLD.closed_through)) THEN
        RAISE EXCEPTION 'financial stream cannot rewind';
    END IF;
    RETURN NEW;
END;
$body$ LANGUAGE plpgsql;
CREATE TRIGGER financial_stream_identity BEFORE UPDATE OR DELETE ON oxsum.financial_evidence_streams
    FOR EACH ROW EXECUTE FUNCTION oxsum.financial_stream_identity();
