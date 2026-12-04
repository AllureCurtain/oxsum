-- Prospective explicit aggregate-token media prices. Existing prices remain text-only.
ALTER TABLE oxsum.channel_prices ADD COLUMN media_terms JSONB;
