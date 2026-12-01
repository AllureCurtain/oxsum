-- Run with the migration/database owner on a fresh, migrated Cala database:
-- psql -v ON_ERROR_STOP=1 -v runtime_role=oxsum_runtime -f scripts/accounting-runtime-role.sql
-- The login must already exist and must not own this database or its schemas.
-- Reapply after an intentional schema migration or a restore (ACLs are separate).
\set ON_ERROR_STOP on
SELECT set_config('oxsum.grant_runtime_role', :'runtime_role', false);
DO $$
DECLARE runtime_role text := current_setting('oxsum.grant_runtime_role');
BEGIN
    IF NOT EXISTS (SELECT 1 FROM oxsum.accounting_runtime WHERE readiness='ready')
        OR EXISTS (SELECT 1 FROM pg_namespace WHERE left(nspname,7)='ledger_') THEN
        RAISE EXCEPTION 'runtime grants require a migrated Cala candidate database';
    END IF;
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname=runtime_role AND NOT rolsuper
        AND NOT rolcreatedb AND NOT rolcreaterole AND NOT rolbypassrls)
        OR EXISTS (SELECT 1 FROM pg_database d JOIN pg_roles r ON r.oid=d.datdba
            WHERE d.datname=current_database() AND r.rolname=runtime_role)
        OR EXISTS (SELECT 1 FROM pg_namespace n JOIN pg_roles r ON r.oid=n.nspowner
            WHERE n.nspname IN ('public','oxsum') AND r.rolname=runtime_role)
        OR EXISTS (SELECT 1 FROM pg_auth_members m JOIN pg_roles r ON r.oid=m.member
            WHERE r.rolname=runtime_role)
        OR EXISTS (SELECT 1 FROM pg_class c JOIN pg_roles r ON r.oid=c.relowner
            WHERE c.relnamespace IN ('public'::regnamespace,'oxsum'::regnamespace)
            AND r.rolname=runtime_role) THEN
        RAISE EXCEPTION 'runtime role must exist without ownership or administrative privileges';
    END IF;
    EXECUTE format('REVOKE CREATE ON DATABASE %I FROM %I',current_database(),runtime_role);
    EXECUTE format('GRANT CONNECT ON DATABASE %I TO %I',current_database(),runtime_role);
    REVOKE CREATE ON SCHEMA public FROM PUBLIC;
    EXECUTE format('REVOKE ALL ON SCHEMA public, oxsum FROM %I',runtime_role);
    EXECUTE format('GRANT USAGE ON SCHEMA public, oxsum TO %I',runtime_role);
    EXECUTE format('GRANT SELECT,INSERT,UPDATE,DELETE ON ALL TABLES IN SCHEMA public,oxsum TO %I',runtime_role);
    EXECUTE format('GRANT USAGE,SELECT ON ALL SEQUENCES IN SCHEMA public,oxsum TO %I',runtime_role);
    -- These are deployment definitions. Customer provisioning creates account
    -- and control-attachment rows; it never edits templates or global controls.
    EXECUTE format('REVOKE INSERT,UPDATE,DELETE ON oxsum._migrations, public._sqlx_migrations,
        oxsum.accounting_runtime, public.cala_journals,public.cala_journal_events,
        public.cala_tx_templates,public.cala_tx_template_events,
        public.cala_velocity_limits,public.cala_velocity_limit_events,
        public.cala_velocity_controls,public.cala_velocity_control_events,
        public.cala_velocity_control_limits FROM %I',runtime_role);
    IF has_database_privilege(runtime_role,current_database(),'CREATE')
        OR has_schema_privilege(runtime_role,'public','CREATE')
        OR has_schema_privilege(runtime_role,'oxsum','CREATE') THEN
        RAISE EXCEPTION 'runtime role retains CREATE through ambient grants; remove them before provisioning';
    END IF;
END $$;
RESET oxsum.grant_runtime_role;
