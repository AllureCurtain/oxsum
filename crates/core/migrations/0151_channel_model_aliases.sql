-- A Business may publish one model through several explicitly mapped channels.
-- Existing mappings retain their identities; application writes serialize on the
-- configuration lock and prohibit cross-Business alias ownership.
ALTER TABLE oxsum.model_aliases DROP CONSTRAINT model_aliases_pkey;
ALTER TABLE oxsum.model_aliases ADD PRIMARY KEY (alias, channel_id);

-- Preserve the actual dispatched identity independently of later channel edits.
ALTER TABLE oxsum.request_attempts ADD COLUMN upstream_model TEXT;
ALTER TABLE oxsum.request_attempts ADD COLUMN protocol TEXT;
