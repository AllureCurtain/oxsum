import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { api } from "../client";
import type { components } from "../schema";

export type BusinessMintRedemptionRequest =
  components["schemas"]["BusinessMintRedemptionRequest"];
export type BusinessMintRedemptionResult =
  components["schemas"]["BusinessMintRedemptionResult"];
export type BusinessRedemptionList = components["schemas"]["BusinessRedemptionList"];
export type CryptoExceptionRow = components["schemas"]["CryptoExceptionRow"];
export type EvmTopupRequest = components["schemas"]["EvmTopupRequest"];
export type EvmIntent = components["schemas"]["EvmIntent"];
export type EvmConfirmRequest = components["schemas"]["EvmConfirmRequest"];
export type EvmConfirmOutcome = components["schemas"]["EvmConfirmOutcome"];
export type EvmDepositSummary = components["schemas"]["EvmDepositSummary"];

function qs(params: Record<string, string | number | undefined | null>): string {
  const sp = new URLSearchParams();
  for (const [k, v] of Object.entries(params)) {
    if (v !== undefined && v !== null && v !== "") sp.set(k, String(v));
  }
  const s = sp.toString();
  return s ? `?${s}` : "";
}

/** List Business-scoped redemption batches and redacted code statuses. */
export function useBusinessRedemptions(
  params?: { status?: "active" | "redeemed" | "expired"; limit?: number },
  enabled = true,
) {
  return useQuery({
    queryKey: ["biz-redemptions", params?.status ?? "", params?.limit ?? 100],
    queryFn: () =>
      api<BusinessRedemptionList>(
        `/business/redemption-codes${qs({
          status: params?.status,
          limit: params?.limit,
        })}`,
      ),
    enabled,
  });
}

/** Mint a Business-scoped batch of plaintext `oxr-...` redemption codes. */
export function useMintBusinessRedemptions() {
  const client = useQueryClient();
  return useMutation({
    mutationFn: (body: BusinessMintRedemptionRequest) =>
      api<BusinessMintRedemptionResult>("/business/redemption-codes", {
        method: "POST",
        body: body as unknown as Record<string, unknown>,
      }),
    retry: false,
    onSuccess: () => client.invalidateQueries({ queryKey: ["biz-redemptions"] }),
  });
}

/** List crypto deposit exceptions across Solana and EVM rails. */
export function useBusinessCryptoExceptions(
  params?: {
    rail?: "solana" | "crypto-evm";
    status?: "underpaid" | "overpaid" | "late" | "flagged";
    limit?: number;
  },
  enabled = true,
) {
  return useQuery({
    queryKey: [
      "biz-crypto-exceptions",
      params?.rail ?? "",
      params?.status ?? "",
      params?.limit ?? 100,
    ],
    queryFn: () =>
      api<CryptoExceptionRow[]>(
        `/business/crypto/exceptions${qs({
          rail: params?.rail,
          status: params?.status,
          limit: params?.limit,
        })}`,
      ),
    enabled,
  });
}

/** Open a non-custodial deterministic EVM stablecoin deposit intent (`0/{index}`). */
export function useEvmTopup() {
  const client = useQueryClient();
  return useMutation({
    mutationFn: (body: EvmTopupRequest) =>
      api<EvmIntent>("/topups/evm", {
        method: "POST",
        body: body as unknown as Record<string, unknown>,
      }),
    retry: false,
    onSuccess: () => client.invalidateQueries({ queryKey: ["evm-deposits"] }),
  });
}

/** Verify on-chain EVM ERC-20 Transfer confirmations and settle idempotently. */
export function useEvmConfirm() {
  const client = useQueryClient();
  return useMutation({
    mutationFn: (body: EvmConfirmRequest) =>
      api<EvmConfirmOutcome>("/topups/evm/confirm", {
        method: "POST",
        body: body as unknown as Record<string, unknown>,
      }),
    retry: false,
    onSuccess: async () => {
      await Promise.all([
        client.invalidateQueries({ queryKey: ["balance"] }),
        client.invalidateQueries({ queryKey: ["entries"] }),
        client.invalidateQueries({ queryKey: ["evm-deposits"] }),
      ]);
    },
  });
}

/** List recent EVM direct deposit intents for the signed-in organization. */
export function useEvmDeposits(limit = 20, enabled = true) {
  return useQuery({
    queryKey: ["evm-deposits", limit],
    queryFn: () => api<EvmDepositSummary[]>(`/topups/evm/deposits${qs({ limit })}`),
    enabled,
    retry: false,
  });
}
