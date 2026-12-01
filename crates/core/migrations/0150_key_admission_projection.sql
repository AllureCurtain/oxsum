-- Derived admission counters projected atomically from actual posting entries
-- inside the same financial transaction as the posting itself. Admission reads
-- these running totals instead of scanning the customer's evidence history per
-- key; the totals can never drift from the books because they move in the
-- commit that moves the money (screening v9). Rows exist only for attributed
-- actors, exactly matching the facts_json->>'actor' correlation of the scan.
CREATE TABLE oxsum.key_admission_daily (
    business_id uuid NOT NULL,
    customer_id uuid NOT NULL,
    actor text NOT NULL,
    booking_date date NOT NULL,
    settled_net_minor bigint NOT NULL,
    PRIMARY KEY (business_id, customer_id, actor, booking_date)
);

CREATE TABLE oxsum.key_admission_holds (
    business_id uuid NOT NULL,
    customer_id uuid NOT NULL,
    actor text NOT NULL,
    pending_net_minor bigint NOT NULL,
    open_debit_events bigint NOT NULL,
    open_credit_events bigint NOT NULL,
    PRIMARY KEY (business_id, customer_id, actor)
);

-- Readers aggregate one actor's rows per admission; writers upsert per event.
CREATE INDEX key_admission_holds_actor ON oxsum.key_admission_holds (business_id, customer_id, actor);
