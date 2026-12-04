/**
 * The "Pay with wallet" control on Topup's Solana sheet (issues #1147, #1232):
 * direct Wallet Standard discovery + `@solana/kit` transaction encoding and
 * JSON-RPC blockhash resolution, with zero legacy `web3.js` / `Buffer` bloat.
 * Loaded lazily (`React.lazy`) so browsers without a wallet only fetch the QR.
 */

import { useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";

import { createSolanaRpc, getBase58Decoder } from "@solana/kit";
import {
  SolanaSignAndSendTransaction,
  type SolanaSignAndSendTransactionFeature,
} from "@solana/wallet-standard-features";
import { getWallets } from "@wallet-standard/app";
import type { Wallet, WalletAccount } from "@wallet-standard/base";

import { Banner } from "./ui/badge";
import { Button } from "./ui/form";
import type { SolanaIntent } from "../api/hooks";
import {
  encodeSolanaTransferTransaction,
  intentTransferTerms,
  parsePublicKey,
  solanaRpcEndpoint,
} from "../lib/solanaTx";
import {
  STANDARD_CONNECT_FEATURE,
  STANDARD_EVENTS_FEATURE,
  solanaChainForCluster,
  usableSolanaWallets,
} from "../lib/solanaWallets";

type EndpointBlock = "mismatch" | "unconfigured";

type WalletPhase =
  | "pick"
  | "ready"
  | "connecting"
  | "sending"
  | "sent";

interface StandardConnectHandle {
  connect: () => Promise<{ accounts: readonly WalletAccount[] }>;
}

interface StandardEventsHandle {
  on: (
    event: "change",
    listener: (properties: { accounts?: readonly WalletAccount[] }) => void,
  ) => () => void;
}

function connectedAccountFor(wallet: Wallet): WalletAccount | null {
  return wallet.accounts.find((account) => parsePublicKey(account.address) !== null) ?? null;
}

export function SolanaWalletPay({
  intent,
  onSent,
}: {
  intent: SolanaIntent;
  /** Fired once with the base58 chain signature when the wallet's send lands. */
  onSent: (signature: string) => void;
}) {
  const { t } = useTranslation();
  const [registered, setRegistered] = useState<readonly Wallet[]>(() => getWallets().get());
  const [, setAccountVersion] = useState(0);

  useEffect(() => {
    const registry = getWallets();
    const refresh = () => setRegistered([...registry.get()]);
    refresh();
    const offRegister = registry.on("register", refresh);
    const offUnregister = registry.on("unregister", refresh);
    return () => {
      offRegister();
      offUnregister();
    };
  }, []);

  const usable = useMemo(
    () => usableSolanaWallets(registered, intent.cluster),
    [registered, intent.cluster],
  );
  const [chosen, setChosen] = useState<Wallet | null>(null);
  const [phase, setPhase] = useState<WalletPhase>("pick");
  const [error, setError] = useState<string | null>(null);
  const active: Wallet | null = chosen ?? (usable.length === 1 ? usable[0] : null);

  useEffect(() => {
    if (chosen && !usable.includes(chosen)) setChosen(null);
  }, [chosen, usable]);

  useEffect(() => {
    if (!active) return;
    const events = (active.features as Record<string, unknown>)[STANDARD_EVENTS_FEATURE] as
      | StandardEventsHandle
      | undefined;
    if (!events?.on) return;
    return events.on("change", () => setAccountVersion((n) => n + 1));
  }, [active]);

  const activeAccount = active ? connectedAccountFor(active) : null;
  const payer = parsePublicKey(activeAccount?.address);
  const terms = useMemo(
    () => intentTransferTerms(intent, payer),
    [intent, payer],
  );

  const endpoint = useMemo(() => solanaRpcEndpoint(intent.cluster), [intent.cluster]);
  const blocked: EndpointBlock | null = "error" in endpoint ? endpoint.error : null;
  const endpointUrl = "ok" in endpoint ? endpoint.ok : null;
  const rpcUrlRef = useRef<string | null>(null);
  const rpcRef = useRef<ReturnType<typeof createSolanaRpc> | null>(null);
  if (rpcUrlRef.current !== endpointUrl) {
    rpcUrlRef.current = endpointUrl;
    rpcRef.current = endpointUrl === null ? null : createSolanaRpc(endpointUrl);
  }

  if (usable.length === 0) {
    return <p className="text-xs text-muted">{t("topup.solanaWalletNone")}</p>;
  }

  const pay = async (wallet: Wallet) => {
    setError(null);
    if (blocked !== null || rpcRef.current === null) {
      setError(
        blocked === "mismatch"
          ? t("topup.solanaWalletClusterMismatch", { cluster: intent.cluster })
          : t("topup.solanaWalletClusterUnconfigured", { cluster: intent.cluster }),
      );
      return;
    }
    try {
      setPhase("connecting");
      let account = connectedAccountFor(wallet);
      if (account === null) {
        const connectFeature = (wallet.features as Record<string, unknown>)[
          STANDARD_CONNECT_FEATURE
        ] as StandardConnectHandle | undefined;
        if (!connectFeature?.connect) {
          throw new Error(t("topup.solanaWalletRejected"));
        }
        const connected = await connectFeature.connect();
        account =
          connected.accounts.find((item) => parsePublicKey(item.address) !== null) ??
          connectedAccountFor(wallet);
      }
      const connectedPayer = parsePublicKey(account?.address);
      if (account === null || connectedPayer === null) {
        throw new Error(t("topup.solanaWalletRejected"));
      }
      const built = intentTransferTerms(intent, connectedPayer);
      if (built === null) {
        throw new Error(t("topup.solanaWalletBadIntent"));
      }

      setPhase("sending");
      const { value: latestBlockhash } = await rpcRef.current
        .getLatestBlockhash({ commitment: "confirmed" })
        .send();
      const transaction = await encodeSolanaTransferTransaction(built, latestBlockhash);

      const sendFeature = (wallet.features as unknown as Partial<SolanaSignAndSendTransactionFeature>)[
        SolanaSignAndSendTransaction
      ];
      if (!sendFeature?.signAndSendTransaction) {
        throw new Error(t("topup.solanaWalletFailed"));
      }
      const outputs = await sendFeature.signAndSendTransaction({
        account,
        chain: solanaChainForCluster(intent.cluster),
        transaction,
        options: { preflightCommitment: "confirmed" },
      });
      const signatureBytes = outputs[0]?.signature;
      if (!signatureBytes) {
        throw new Error(t("topup.solanaWalletFailed"));
      }
      const signature = getBase58Decoder().decode(signatureBytes);
      setPhase("sent");
      onSent(signature);
    } catch (e) {
      const message = e instanceof Error ? e.message : "";
      setPhase(active ? "ready" : "pick");
      setError(
        /reject|declin|cancel/i.test(message)
          ? t("topup.solanaWalletRejected")
          : t("topup.solanaWalletFailed"),
      );
    }
  };

  const busy = phase === "connecting" || phase === "sending";
  return (
    <div className="flex flex-col gap-2">
      {active === null ? (
        <div className="flex flex-wrap items-center gap-2">
          <span className="text-xs font-medium text-ink">{t("topup.solanaWalletPick")}</span>
          {usable.map((wallet) => (
            <Button
              key={String(wallet.name)}
              type="button"
              tone="ghost"
              onClick={() => setChosen(wallet)}
            >
              {wallet.icon ? (
                <img src={wallet.icon} alt="" className="size-4 rounded-sm" aria-hidden />
              ) : null}
              {String(wallet.name)}
            </Button>
          ))}
        </div>
      ) : (
        <div className="flex flex-wrap items-center gap-3">
          <Button
            type="button"
            onClick={() => void pay(active)}
            isLoading={busy}
            loadingText={
              phase === "connecting"
                ? t("topup.solanaWalletConnecting")
                : t("topup.solanaWalletSending")
            }
            disabled={phase === "sent" || usable.length === 0 || blocked !== null}
          >
            {t("topup.solanaWalletPay", { wallet: String(active.name) })}
          </Button>
          {usable.length > 1 && !busy && phase !== "sent" ? (
            <button
              type="button"
              className="text-xs text-muted underline underline-offset-2"
              onClick={() => setChosen(null)}
            >
              {t("topup.solanaWalletChange")}
            </button>
          ) : null}
        </div>
      )}
      {phase === "sent" ? (
        <p className="text-xs text-muted" role="status">
          {t("topup.solanaWalletSent")}
        </p>
      ) : null}
      {error ? <Banner tone="warn">{error}</Banner> : null}
      {active !== null && payer !== null && terms === null ? (
        <Banner tone="warn">{t("topup.solanaWalletBadIntent")}</Banner>
      ) : null}
      {blocked === "mismatch" ? (
        <Banner tone="warn">
          {t("topup.solanaWalletClusterMismatch", { cluster: intent.cluster })}
        </Banner>
      ) : null}
      {blocked === "unconfigured" ? (
        <Banner tone="warn">
          {t("topup.solanaWalletClusterUnconfigured", { cluster: intent.cluster })}
        </Banner>
      ) : null}
    </div>
  );
}

export default SolanaWalletPay;
