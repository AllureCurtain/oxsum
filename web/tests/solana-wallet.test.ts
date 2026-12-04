import assert from "node:assert/strict";
import test from "node:test";

import {
  AccountRole,
  address,
  blockhash,
  isOffCurveAddress,
} from "@solana/kit";
import { SYSTEM_PROGRAM_ADDRESS } from "@solana-program/system";
import {
  ASSOCIATED_TOKEN_PROGRAM_ADDRESS,
  TOKEN_PROGRAM_ADDRESS,
  findAssociatedTokenPda,
} from "@solana-program/token";
import { SolanaSignAndSendTransaction } from "@solana/wallet-standard-features";
import type { Wallet } from "@wallet-standard/base";

import {
  buildSolanaTransfer,
  encodeSolanaTransferTransaction,
  intentTransferTerms,
  parsePublicKey,
  solanaEndpointCluster,
  solanaRpcEndpoint,
} from "../src/lib/solanaTx.ts";
import {
  STANDARD_CONNECT_FEATURE,
  solanaChainForCluster,
  usableSolanaWallets,
} from "../src/lib/solanaWallets.ts";

const PAY_TO = address("EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v");
const PAYER = address("4uQeVj5tqViQh7yWWGStvkEG1Zmhx6uasJtWCJziofM");
const REFERENCE = address("8opHzTAnfzRpPEx21XtnrVTX28YQuCpAjcn1PczScKh");
const MINT = address("Gh9ZwEmdLJ8DscnNT79r5xY69sL2w8hDB2J5r5h1k2tT");
// Real Squads v4 vault PDA (`getVaultPda(multisig, 0)` for `C46NEXuBLRJjJhfAsKBUxUYdxSBQUPc3SXQFRBTXfupC`).
const SQUADS_VAULT = address("65kaU3KWZJCEz11vrCQfUZMc5AWSTzkFybwKD5BckLH8");

const SPL_INTENT = {
  payTo: PAY_TO,
  amountLamports: 1_234_500,
  assetDecimals: 6,
  reference: REFERENCE,
  splToken: MINT,
};
const SOL_INTENT = { ...SPL_INTENT, amountLamports: 5_000, assetDecimals: 9, splToken: null };

test("parsePublicKey accepts base58 and refuses malformed input", () => {
  assert.equal(parsePublicKey(PAY_TO), PAY_TO);
  assert.equal(parsePublicKey("not-a-key"), null);
  assert.equal(parsePublicKey(""), null);
  assert.equal(parsePublicKey(null), null);
});

test("intentTransferTerms pins the intent's keys and rejects a bad shape", () => {
  const terms = intentTransferTerms(SPL_INTENT, PAYER);
  assert.ok(terms !== null);
  assert.equal(terms.payTo, PAY_TO);
  assert.equal(terms.reference, REFERENCE);
  assert.equal(terms.splToken, MINT);
  assert.equal(terms.baseUnits, 1_234_500);
  assert.equal(intentTransferTerms(SPL_INTENT, null), null);
  assert.equal(intentTransferTerms({ ...SPL_INTENT, payTo: "bogus" }, PAYER), null);
  assert.equal(intentTransferTerms({ ...SPL_INTENT, amountLamports: 0 }, PAYER), null);
  assert.equal(intentTransferTerms({ ...SPL_INTENT, splToken: "bogus" }, PAYER), null);
});

test("a SOL intent builds one transfer carrying the reference read-only", async () => {
  const terms = intentTransferTerms(SOL_INTENT, PAYER);
  assert.ok(terms !== null);
  const instructions = await buildSolanaTransfer(terms);
  assert.equal(instructions.length, 1);
  const ix = instructions[0];
  assert.equal(ix.programAddress, SYSTEM_PROGRAM_ADDRESS);
  const accounts = ix.accounts ?? [];
  assert.equal(accounts.length, 3);
  assert.equal(accounts[0].address, PAYER);
  assert.equal(accounts[0].role, AccountRole.WRITABLE_SIGNER);
  assert.equal(accounts[1].address, PAY_TO);
  assert.equal(accounts[1].role, AccountRole.WRITABLE);
  assert.equal(accounts[2].address, REFERENCE);
  assert.equal(accounts[2].role, AccountRole.READONLY);

  const wire = await encodeSolanaTransferTransaction(terms, {
    blockhash: blockhash("11111111111111111111111111111111"),
    lastValidBlockHeight: 1n,
  });
  assert.ok(wire instanceof Uint8Array && wire.length > 0);
});

test("an SPL intent derives ATAs and appends the marker on TransferChecked", async () => {
  const terms = intentTransferTerms(SPL_INTENT, PAYER);
  assert.ok(terms !== null);
  const instructions = await buildSolanaTransfer(terms);
  assert.equal(instructions.length, 2);
  const [createAta, transfer] = instructions;
  assert.equal(createAta.programAddress, ASSOCIATED_TOKEN_PROGRAM_ADDRESS);
  assert.equal(transfer.programAddress, TOKEN_PROGRAM_ADDRESS);
  const accounts = transfer.accounts ?? [];
  const marker = accounts.find((account) => account.address === REFERENCE);
  assert.ok(marker !== undefined);
  assert.equal(marker.role, AccountRole.READONLY);
  const destAta = accounts[2].address;
  assert.notEqual(destAta, PAY_TO);
});

test("an SPL intent pays a Squads vault — an off-curve payTo (issue #1180)", async () => {
  assert.equal(isOffCurveAddress(SQUADS_VAULT), true);
  const terms = intentTransferTerms(
    { ...SPL_INTENT, payTo: SQUADS_VAULT },
    PAYER,
  );
  assert.ok(terms !== null);
  const instructions = await buildSolanaTransfer(terms);
  assert.equal(instructions.length, 2);
  const [createAta, transfer] = instructions;
  const [expectedAta] = await findAssociatedTokenPda({
    owner: SQUADS_VAULT,
    tokenProgram: TOKEN_PROGRAM_ADDRESS,
    mint: MINT,
  });
  assert.equal(createAta.accounts?.[1].address, expectedAta);
  assert.equal(createAta.accounts?.[2].address, SQUADS_VAULT);
  assert.equal(transfer.accounts?.[2].address, expectedAta);
  const marker = transfer.accounts?.find((account) => account.address === REFERENCE);
  assert.ok(marker !== undefined);
  assert.equal(marker.role, AccountRole.READONLY);
});

test("usableSolanaWallets keeps compatible Solana wallets and deduplicates", () => {
  const fakeWallet = (
    name: string,
    chains: Wallet["chains"],
    features: Record<string, unknown>,
  ): Wallet => ({
    version: "1.0.0",
    name,
    icon: "data:image/svg+xml;base64,AA==",
    chains,
    features,
    accounts: [],
  }) as unknown as Wallet;

  const validFeatures = {
    [STANDARD_CONNECT_FEATURE]: { version: "1.0.0", connect: async () => ({ accounts: [] }) },
    [SolanaSignAndSendTransaction]: { version: "1.0.0", signAndSendTransaction: async () => [] },
  };
  const list = usableSolanaWallets(
    [
      fakeWallet("Phantom", ["solana:mainnet", "solana:devnet"], validFeatures),
      fakeWallet("Solflare", ["solana:devnet"], validFeatures),
      fakeWallet("Phantom", ["solana:mainnet"], validFeatures),
      fakeWallet("MissingSend", ["solana:devnet"], { [STANDARD_CONNECT_FEATURE]: {} }),
      fakeWallet("EthereumOnly", ["eip155:1"], validFeatures),
    ],
    "devnet",
  );
  assert.deepEqual(
    list.map((wallet) => String(wallet.name)),
    ["Phantom", "Solflare"],
  );
  assert.equal(solanaChainForCluster("mainnet-beta"), "solana:mainnet");
  assert.equal(solanaChainForCluster("devnet"), "solana:devnet");
  assert.equal(solanaChainForCluster("testnet"), "solana:testnet");
  assert.equal(usableSolanaWallets([], "mainnet-beta").length, 0);
});

test("solanaRpcEndpoint answers the public endpoint for a mainnet intent only", () => {
  assert.deepEqual(solanaRpcEndpoint("mainnet-beta"), {
    ok: "https://api.mainnet-beta.solana.com",
  });
  assert.deepEqual(solanaRpcEndpoint("devnet"), {
    error: "unconfigured",
    cluster: "devnet",
  });
  assert.deepEqual(solanaRpcEndpoint("testnet"), {
    error: "unconfigured",
    cluster: "testnet",
  });
});

test("solanaEndpointCluster reads devnet/testnet/localhost shapes, else mainnet", () => {
  assert.equal(solanaEndpointCluster("https://api.devnet.solana.com"), "devnet");
  assert.equal(solanaEndpointCluster("http://127.0.0.1:8899"), "devnet");
  assert.equal(solanaEndpointCluster("http://localhost:8899"), "devnet");
  assert.equal(solanaEndpointCluster("https://api.testnet.solana.com"), "testnet");
  assert.equal(solanaEndpointCluster("https://mainnet.helius-rpc.com/?api-key=x"), "mainnet-beta");
  assert.equal(solanaEndpointCluster("https://api.mainnet-beta.solana.com"), "mainnet-beta");
});
