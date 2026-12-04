/**
 * Wallet Standard discovery and filtering for the "pay with wallet" flow
 * (issues #1147, #1232). Replaces legacy `@solana/wallet-adapter-*` wrappers
 * with direct `@wallet-standard/*` checks.
 */

import { SolanaSignAndSendTransaction } from "@solana/wallet-standard-features";
import type { IdentifierString, Wallet } from "@wallet-standard/base";

import type { SolanaCluster } from "./solanaPay";

export const STANDARD_CONNECT_FEATURE = "standard:connect";
export const STANDARD_EVENTS_FEATURE = "standard:events";

/** Maps oxsum's cluster label to the Wallet Standard Solana chain identifier. */
export function solanaChainForCluster(cluster: SolanaCluster): IdentifierString {
  switch (cluster) {
    case "mainnet-beta":
      return "solana:mainnet";
    case "devnet":
      return "solana:devnet";
    case "testnet":
      return "solana:testnet";
  }
}

/**
 * Returns registered Wallet Standard wallets that can connect and sign+send
 * Solana transactions for the requested cluster, deduplicated by wallet name.
 */
export function usableSolanaWallets(
  wallets: readonly Wallet[],
  cluster?: SolanaCluster,
): Wallet[] {
  const targetChain = cluster ? solanaChainForCluster(cluster) : null;
  const seen = new Set<string>();
  const usable: Wallet[] = [];
  for (const wallet of wallets) {
    const features = wallet.features as Record<string, unknown>;
    if (!(STANDARD_CONNECT_FEATURE in features)) continue;
    if (!(SolanaSignAndSendTransaction in features)) continue;
    const chains = wallet.chains ?? [];
    const supportsChain = targetChain
      ? chains.includes(targetChain) || chains.some((c) => c.startsWith("solana:"))
      : chains.length === 0 || chains.some((c) => c.startsWith("solana:"));
    if (!supportsChain) continue;
    const name = String(wallet.name);
    if (seen.has(name)) continue;
    seen.add(name);
    usable.push(wallet);
  }
  return usable;
}
