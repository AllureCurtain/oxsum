-- Expand payment rail CHECK constraints for MoR (Creem, Dodo Payments),
-- opt-in domestic EPay, and PR-5 NOWPayments, and store rail-specific options
-- plus optional minimum order thresholds on immutable merchant versions.

ALTER TABLE oxsum.merchant_accounts
    DROP CONSTRAINT merchant_accounts_rail_check,
    ADD CONSTRAINT merchant_accounts_rail_check
        CHECK (rail IN (
            'hyperswitch', 'stripe', 'airwallex',
            'creem', 'dodo', 'epay', 'nowpayments'
        ));

ALTER TABLE oxsum.merchant_environment_bootstrap
    DROP CONSTRAINT merchant_environment_bootstrap_rail_check,
    ADD CONSTRAINT merchant_environment_bootstrap_rail_check
        CHECK (rail IN (
            'hyperswitch', 'stripe', 'airwallex',
            'creem', 'dodo', 'epay', 'nowpayments'
        ));

ALTER TABLE oxsum.merchant_checkout_routes
    DROP CONSTRAINT merchant_checkout_routes_rail_check,
    ADD CONSTRAINT merchant_checkout_routes_rail_check
        CHECK (rail IN (
            'hyperswitch', 'stripe', 'airwallex',
            'creem', 'dodo', 'epay', 'nowpayments'
        ));

ALTER TABLE oxsum.deposits
    DROP CONSTRAINT deposits_rail_check,
    ADD CONSTRAINT deposits_rail_check
        CHECK (rail IN (
            'manual', 'redemption', 'stripe', 'crypto-evm', 'x402',
            'airwallex', 'hyperswitch', 'solana',
            'creem', 'dodo', 'epay', 'nowpayments'
        ));

-- merchant_versions_immutable only blocks UPDATE/DELETE; ADD COLUMN with defaults is safe.
ALTER TABLE oxsum.merchant_versions
    ADD COLUMN rail_options jsonb NOT NULL DEFAULT '{}'::jsonb,
    ADD COLUMN min_order_minor bigint CHECK (min_order_minor IS NULL OR min_order_minor > 0);
