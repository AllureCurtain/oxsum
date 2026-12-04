/**
 * Solana Pay transaction builder and RPC cluster checks on `@solana/kit`
 * (issues #1147, #1180, #1181, #1232).
 *
 * Given an opened intent's terms — `payTo`, `amountLamports`, `assetDecimals`,
 * the `reference` marker, and `splToken` when the rail priced an SPL asset —
 * build the Kit instructions and compile unsigned wire transaction bytes for a
 * Wallet Standard wallet to sign and send.
 *
 * The instruction accounts mirror the Solana Pay recipe the `solana:` URL
 * encodes: `reference` rides as a *read-only, non-signer* account key appended
 * to the transfer instruction, so the rail's
 * `getSignaturesForAddress(reference)` finds the paying transaction exactly as
 * it does for a scanned QR.
 */

import {
  AccountRole,
  type Address,
  type Instruction,
  address,
  appendTransactionMessageInstructions,
  compileTransaction,
  createNoopSigner,
  createTransactionMessage,
  getTransactionEncoder,
  isAddress,
  pipe,
  setTransactionMessageFeePayer,
  setTransactionMessageLifetimeUsingBlockhash,
} from "@solana/kit";
import { getTransferSolInstruction } from "@solana-program/system";
import {
  TOKEN_PROGRAM_ADDRESS,
  findAssociatedTokenPda,
  getCreateAssociatedTokenIdempotentInstruction,
  getTransferCheckedInstruction,
} from "@solana-program/token";

import type { SolanaIntent } from "../api/hooks";
import type { SolanaCluster } from "./solanaPay";

/** Latest blockhash lifetime shape returned by Kit `getLatestBlockhash`. */
export type SolanaBlockhashLifetime = Parameters<
  typeof setTransactionMessageLifetimeUsingBlockhash
>[0];

/**
 * The terms the transfer needs, read off the opened intent plus the wallet's
 * connected account address (`payer`).
 */
export interface SolanaTransferTerms {
  payer: Address;
  payTo: Address;
  /** lamports for SOL, the mint's base units for SPL — `amountLamports` */
  baseUnits: number;
  /** the locked asset's decimals (9 for SOL, the mint's own for SPL) */
  assetDecimals: number;
  /** the per-intent marker account — appended read-only non-signer */
  reference: Address;
  /** the SPL mint when the intent priced a token; `null` for native SOL */
  splToken: Address | null;
}

/** Parses a base58 Solana address, returning `null` on malformed input. */
export function parsePublicKey(text: string | null | undefined): Address | null {
  if (!text) return null;
  const trimmed = text.trim();
  if (!isAddress(trimmed)) return null;
  return address(trimmed);
}

/** Reads the intent's string terms into typed Kit addresses; returns `null` when
 * any address or the amount cannot form an honest transaction. */
export function intentTransferTerms(
  intent: Pick<
    SolanaIntent,
    "payTo" | "amountLamports" | "assetDecimals" | "reference" | "splToken"
  >,
  payer: Address | null,
): SolanaTransferTerms | null {
  const payTo = parsePublicKey(intent.payTo);
  const reference = parsePublicKey(intent.reference);
  const splToken = intent.splToken ? parsePublicKey(intent.splToken) : null;
  if (payer === null || payTo === null || reference === null) return null;
  if (intent.splToken && splToken === null) return null;
  if (!Number.isSafeInteger(intent.amountLamports) || intent.amountLamports <= 0) {
    return null;
  }
  if (!Number.isSafeInteger(intent.assetDecimals) || intent.assetDecimals < 0) {
    return null;
  }
  return {
    payer,
    payTo,
    baseUnits: intent.amountLamports,
    assetDecimals: intent.assetDecimals,
    reference,
    splToken,
  };
}

/** Appends `reference` to an instruction's account metas as read-only non-signer. */
function withReference(ix: Instruction, reference: Address): Instruction {
  const existing = ix.accounts ?? [];
  if (existing.some((account) => account.address === reference)) {
    return ix;
  }
  return {
    ...ix,
    accounts: [...existing, { address: reference, role: AccountRole.READONLY }],
  };
}

/**
 * Builds the transfer instructions for `terms`. For SOL: one SystemProgram
 * `transferSol` carrying `reference`. For SPL: derives sender & recipient ATAs
 * via `findAssociatedTokenPda` (supports off-curve owners such as Squads v4
 * vaults, issue #1180), prepends `createAssociatedTokenIdempotent`, and
 * transfers via `transferChecked` carrying `reference`.
 */
export async function buildSolanaTransfer(
  terms: SolanaTransferTerms,
): Promise<Instruction[]> {
  const payerSigner = createNoopSigner(terms.payer);
  if (terms.splToken === null) {
    const transfer = getTransferSolInstruction({
      source: payerSigner,
      destination: terms.payTo,
      amount: BigInt(terms.baseUnits),
    });
    return [withReference(transfer, terms.reference)];
  }

  const mint = terms.splToken;
  const [[sourceAta], [destAta]] = await Promise.all([
    findAssociatedTokenPda({
      owner: terms.payer,
      tokenProgram: TOKEN_PROGRAM_ADDRESS,
      mint,
    }),
    findAssociatedTokenPda({
      owner: terms.payTo,
      tokenProgram: TOKEN_PROGRAM_ADDRESS,
      mint,
    }),
  ]);

  const createAta = getCreateAssociatedTokenIdempotentInstruction({
    payer: payerSigner,
    ata: destAta,
    owner: terms.payTo,
    mint,
  });

  const transfer = getTransferCheckedInstruction({
    source: sourceAta,
    mint,
    destination: destAta,
    authority: payerSigner,
    amount: BigInt(terms.baseUnits),
    decimals: terms.assetDecimals,
  });

  return [createAta, withReference(transfer, terms.reference)];
}

/**
 * Compiles `terms` with `latestBlockhash` into serialized legacy transaction wire
 * bytes suitable for Wallet Standard `solana:signAndSendTransaction`.
 */
export async function encodeSolanaTransferTransaction(
  terms: SolanaTransferTerms,
  latestBlockhash: SolanaBlockhashLifetime,
): Promise<Uint8Array> {
  const instructions = await buildSolanaTransfer(terms);
  const message = pipe(
    createTransactionMessage({ version: 0 }),
    (m) => setTransactionMessageFeePayer(terms.payer, m),
    (m) => setTransactionMessageLifetimeUsingBlockhash(latestBlockhash, m),
    (m) => appendTransactionMessageInstructions(instructions, m),
  );
  const compiled = compileTransaction(message);
  return new Uint8Array(getTransactionEncoder().encode(compiled));
}

const MAINNET_PUBLIC_ENDPOINT = "https://api.mainnet-beta.solana.com";

/**
 * Infers the Solana cluster from an RPC endpoint URL (issue #1181), mirroring
 * `crates/integrations/src/solana.rs` so a build-time `VITE_SOLANA_RPC_URL` is
 * always cross-checked against the payment intent's `cluster`.
 */
export function solanaEndpointCluster(endpoint: string): SolanaCluster {
  const lower = endpoint.toLowerCase();
  if (
    lower.includes("devnet") ||
    lower.includes("localhost") ||
    lower.includes("127.0.0.1") ||
    lower.includes("[::1]")
  ) {
    return "devnet";
  }
  if (lower.includes("testnet")) return "testnet";
  return "mainnet-beta";
}

/** Browser RPC resolution result (issue #1181). */
export type SolanaEndpointResolution =
  | { ok: string }
  | { error: "mismatch" | "unconfigured"; cluster: SolanaCluster };

/**
 * Resolves the browser RPC endpoint for `cluster`, refusing mismatched or
 * unconfigured non-mainnet clusters so the user falls back to the QR path.
 */
export function solanaRpcEndpoint(cluster: SolanaCluster): SolanaEndpointResolution {
  const configured = import.meta.env?.VITE_SOLANA_RPC_URL;
  if (typeof configured === "string" && configured.trim() !== "") {
    const endpoint = configured.trim();
    const implied = solanaEndpointCluster(endpoint);
    if (implied !== cluster) {
      return { error: "mismatch", cluster: implied };
    }
    return { ok: endpoint };
  }
  if (cluster === "mainnet-beta") return { ok: MAINNET_PUBLIC_ENDPOINT };
  return { error: "unconfigured", cluster };
}
