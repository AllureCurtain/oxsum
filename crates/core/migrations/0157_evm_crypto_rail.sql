-- Direct non-custodial EVM stablecoin rail (watch-only BIP-32 xpub addresses,
-- bounded getLogs scan cursors, and strict ERC-20 txHash + logIndex uniqueness).

CREATE TABLE IF NOT EXISTS oxsum.evm_hd_cursors (
    chain_id bigint PRIMARY KEY,
    next_index bigint NOT NULL DEFAULT 0 CHECK (next_index >= 0),
    updated_at timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE IF NOT EXISTS oxsum.evm_deposit_addresses (
    deposit_id uuid PRIMARY KEY REFERENCES oxsum.deposits(deposit_id) ON DELETE RESTRICT,
    chain_id bigint NOT NULL,
    chain_key text NOT NULL,
    asset_key text NOT NULL,
    derivation_index bigint NOT NULL CHECK (derivation_index >= 0),
    deposit_address text NOT NULL,
    token_contract text NOT NULL,
    token_decimals integer NOT NULL CHECK (token_decimals >= 0 AND token_decimals <= 30),
    expected_base_units numeric(78, 0) NOT NULL CHECK (expected_base_units > 0),
    min_confirmations integer NOT NULL CHECK (min_confirmations >= 1),
    current_confirmations integer NOT NULL DEFAULT 0 CHECK (current_confirmations >= 0),
    expires_at timestamptz NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (chain_id, deposit_address),
    UNIQUE (chain_id, derivation_index)
);

CREATE TABLE IF NOT EXISTS oxsum.evm_scan_cursors (
    chain_id bigint PRIMARY KEY,
    last_scanned_block bigint NOT NULL CHECK (last_scanned_block >= 0),
    updated_at timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS evm_deposit_addresses_chain_expires_idx
    ON oxsum.evm_deposit_addresses (chain_id, expires_at);

CREATE UNIQUE INDEX IF NOT EXISTS deposits_evm_tx_log_unique
    ON oxsum.deposits ((meta->>'chainId'), (meta->>'txHash'), (meta->>'logIndex'))
    WHERE rail = 'crypto-evm' AND meta->>'txHash' IS NOT NULL;
