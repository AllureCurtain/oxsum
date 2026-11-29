-- Shared read projections of authoritative engine entries and immutable facts.
-- These views store no money, allocate no per-customer objects and cannot post.
-- numeric::bigint rounds fractions. Reject noninteger and out-of-range data
-- before conversion; a corrupt engine value must abort the read.
CREATE FUNCTION oxsum.accounting_exact_minor(value numeric) RETURNS bigint
LANGUAGE plpgsql IMMUTABLE STRICT PARALLEL SAFE AS $$
BEGIN
    IF value <> trunc(value) OR value < 0 OR value > 9223372036854775807 THEN
        RAISE EXCEPTION 'invalid accounting minor amount' USING ERRCODE = '22003';
    END IF;
    RETURN value::bigint;
END;
$$;

CREATE VIEW oxsum.financial_event_rows AS
SELECT r.business_id, r.customer_id, o.tenant_id, r.event_id AS entry_id,
       r.position AS log_index, r.digest AS content_hash,
       TIMESTAMPTZ 'epoch' + (r.record_json->>'recordedMicros')::bigint * INTERVAL '1 microsecond' AS recorded_at,
       ((r.record_json->>'bookingDay')::integer + DATE '1970-01-01') AS booking_date, COALESCE((f.facts_json->>'valueDay')::integer + DATE '1970-01-01', ((r.record_json->>'bookingDay')::integer + DATE '1970-01-01')) AS value_date,
       convert_to(f.facts_json->>'sourceKey', 'UTF8') AS idempotency_key,
       f.facts_json->>'description' AS description,
       f.facts_json->>'actor' AS provenance_actor,
       f.facts_json->>'correlation' AS provenance_correlation,
       f.facts_json->>'source' AS provenance_source,
       f.facts_json->>'kind' AS kind,
       f.facts_json->>'document' AS document_id,
       (f.facts_json->>'reverses')::uuid AS reverses,
       r.source_kind, r.source_id, r.action, r.revision,
       r.record_json->>'eventKind' AS event_kind
FROM oxsum.financial_evidence_records r
JOIN oxsum.financial_evidence_facts f USING (business_id,customer_id,event_id)
JOIN oxsum.organizations o ON o.organization_id=r.customer_id;

CREATE VIEW oxsum.accounting_posting_rows AS
SELECT r.business_id,r.customer_id,o.tenant_id,r.event_id AS entry_id,
       l.effect_id,l.entry_id AS engine_entry_id,l.ordinal AS posting_index,
       a.account_id,a.purpose,
       CASE a.purpose
         WHEN 'Liabilities:Wallet' THEN 0 WHEN 'Equity:Bonus' THEN 1
         WHEN 'Equity:Promo' THEN 2 WHEN 'Equity:PromoExpiry' THEN 3
         WHEN 'Liabilities:CreditLine' THEN 4 WHEN 'Assets:CreditFacility' THEN 5
         WHEN 'Assets:Cash' THEN 6 WHEN 'Income:Usage' THEN 7
         WHEN 'Equity:Adjustments' THEN 8 WHEN 'Assets:Receivables' THEN 9
         WHEN 'Income:PlanFees' THEN 10 WHEN 'Income:Discounts' THEN 11
         WHEN 'Liabilities:UnearnedPlanFees' THEN 12 WHEN 'Liabilities:RefundPayable' THEN 13
       END AS account_index,
       lower(v.event->'values'->>'layer') AS layer,
       CASE v.event->'values'->>'direction' WHEN 'debit' THEN 'D' WHEN 'credit' THEN 'C' END AS direction,
       oxsum.accounting_exact_minor((v.event->'values'->>'units')::numeric) AS amount_minor,
       v.event->'values'->>'currency' AS currency
FROM oxsum.financial_evidence_records r
JOIN oxsum.financial_evidence_effects x USING (business_id,customer_id,event_id)
JOIN oxsum.accounting_effect_entries l USING (business_id,customer_id,effect_id)
JOIN oxsum.accounting_accounts a USING (business_id,customer_id,account_id)
JOIN public.cala_entries e ON e.id=l.entry_id AND e.transaction_id=l.effect_id AND e.account_id=l.account_id
JOIN public.cala_entry_events v ON v.id=e.id AND v.sequence=1 AND v.event_type='initialized'
JOIN oxsum.organizations o ON o.organization_id=r.customer_id;

CREATE VIEW oxsum.accounting_account_rows AS
SELECT a.business_id,a.customer_id,o.tenant_id,a.account_id,a.purpose AS path,
       CASE a.purpose
         WHEN 'Liabilities:Wallet' THEN 0 WHEN 'Equity:Bonus' THEN 1
         WHEN 'Equity:Promo' THEN 2 WHEN 'Equity:PromoExpiry' THEN 3
         WHEN 'Liabilities:CreditLine' THEN 4 WHEN 'Assets:CreditFacility' THEN 5
         WHEN 'Assets:Cash' THEN 6 WHEN 'Income:Usage' THEN 7
         WHEN 'Equity:Adjustments' THEN 8 WHEN 'Assets:Receivables' THEN 9
         WHEN 'Income:PlanFees' THEN 10 WHEN 'Income:Discounts' THEN 11
         WHEN 'Liabilities:UnearnedPlanFees' THEN 12 WHEN 'Liabilities:RefundPayable' THEN 13
       END AS account_index, DATE '2026-01-01' AS opened_on
FROM oxsum.accounting_accounts a JOIN oxsum.organizations o ON o.organization_id=a.customer_id;
