import { useEffect, useState, type FormEvent } from "react";
import { useTranslation } from "react-i18next";
import { QRCodeSVG } from "qrcode.react";
import { CheckCircle2, Coins, RefreshCw } from "lucide-react";
import {
  ApiError,
  useDisplay,
  useEvmConfirm,
  useEvmDeposits,
  useEvmTopup,
  type EvmConfirmOutcome,
  type EvmIntent,
} from "../api/hooks";
import {
  Badge,
  Banner,
  Button,
  CopyButton,
  Cr,
  EmptyRows,
  Field,
  Progress,
  TableShell,
  Td,
  TextInput,
} from "./ui";
import { decimalMinor } from "../lib/money";
import { cn } from "../lib/utils";

const EVM_CHAINS = [
  { id: "base", label: "Base" },
  { id: "arbitrum", label: "Arbitrum" },
  { id: "polygon", label: "Polygon" },
  { id: "optimism", label: "Optimism" },
  { id: "bsc", label: "BNB Chain" },
  { id: "ethereum", label: "Ethereum" },
] as const;

const EVM_ASSETS = [
  { id: "usdc", label: "USDC" },
  { id: "usdt", label: "USDT" },
] as const;

const PRESET_USD = ["10", "25", "50", "100"] as const;

/**
 * Customer non-custodial EVM stablecoin direct deposit flow (`#topup -> Crypto Direct`).
 * Allocates a per-intent HD watch-only deposit address (`POST /topups/evm`), renders
 * its QR code + amount, and polls/confirms ERC-20 transfer finality (`POST /topups/evm/confirm`).
 */
export function EvmDirectPay() {
  const { t } = useTranslation();
  const display = useDisplay();
  const create = useEvmTopup();
  const confirm = useEvmConfirm();
  const deposits = useEvmDeposits(10);

  const [chain, setChain] = useState<string>("base");
  const [asset, setAsset] = useState<string>("usdc");
  const [amount, setAmount] = useState("25");
  const [intent, setIntent] = useState<EvmIntent | null>(null);
  const [txHash, setTxHash] = useState("");
  const [outcome, setOutcome] = useState<EvmConfirmOutcome | null>(null);
  const [validation, setValidation] = useState<string | null>(null);

  const settled = Boolean(outcome?.entryId || outcome?.status === "settled" || outcome?.status === "credited");

  useEffect(() => {
    if (!intent || settled) return;
    const timer = setInterval(() => {
      confirm.mutate(
        { depositId: intent.depositId, txHash: txHash.trim() || null },
        { onSuccess: (res) => setOutcome(res) },
      );
    }, 10_000);
    return () => clearInterval(timer);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [intent?.depositId, settled, txHash]);

  function handleOpen(e: FormEvent) {
    e.preventDefault();
    setValidation(null);
    const minor = decimalMinor(amount, 6);
    if (minor == null || minor <= 0) {
      setValidation(t("topup.evm.invalidAmount"));
      return;
    }
    setOutcome(null);
    create.mutate(
      { chain, asset, amountMinor: minor, idempotencyKey: crypto.randomUUID() },
      { onSuccess: (res) => setIntent(res) },
    );
  }

  function handleCheckConfirm() {
    if (!intent) return;
    confirm.mutate(
      { depositId: intent.depositId, txHash: txHash.trim() || null },
      { onSuccess: (res) => setOutcome(res) },
    );
  }

  const confCurrent = outcome?.currentConfirmations ?? intent?.currentConfirmations ?? 0;
  const confRequired = outcome?.minConfirmations ?? intent?.minConfirmations ?? 1;
  const confPercent = confRequired > 0 ? Math.min(100, Math.round((confCurrent / confRequired) * 100)) : 0;

  return (
    <div className="flex flex-col gap-5">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <p className="text-sm text-muted">{t("topup.evm.intro")}</p>
        <Badge tone="success">{t("topup.evm.zeroFee")}</Badge>
      </div>

      <form onSubmit={handleOpen} className="flex flex-col gap-4">
        <div className="flex flex-col gap-2">
          <span className="text-xs font-medium text-muted">{t("topup.evm.chainLabel")}</span>
          <div className="flex flex-wrap gap-1.5">
            {EVM_CHAINS.map((c) => {
              const active = chain === c.id;
              return (
                <button
                  key={c.id}
                  type="button"
                  aria-pressed={active}
                  onClick={() => setChain(c.id)}
                  className={cn(
                    "min-h-9 rounded-lg border px-3 py-1.5 text-xs font-medium transition-colors",
                    active
                      ? "border-primary bg-primary-soft text-primary"
                      : "border-line bg-surface text-muted hover:text-ink",
                  )}
                >
                  {c.label}
                </button>
              );
            })}
          </div>
        </div>

        <div className="flex flex-col gap-2">
          <span className="text-xs font-medium text-muted">{t("topup.evm.assetLabel")}</span>
          <div className="flex flex-wrap gap-1.5">
            {EVM_ASSETS.map((a) => {
              const active = asset === a.id;
              return (
                <button
                  key={a.id}
                  type="button"
                  aria-pressed={active}
                  onClick={() => setAsset(a.id)}
                  className={cn(
                    "min-h-9 rounded-lg border px-3.5 py-1.5 text-xs font-medium transition-colors",
                    active
                      ? "border-primary bg-primary-soft text-primary"
                      : "border-line bg-surface text-muted hover:text-ink",
                  )}
                >
                  {a.label}
                </button>
              );
            })}
          </div>
        </div>

        <div className="flex flex-col gap-2">
          <span className="text-xs font-medium text-muted">{t("topup.evm.amountLabel")}</span>
          <div className="flex flex-wrap gap-1.5">
            {PRESET_USD.map((preset) => (
              <button
                key={preset}
                type="button"
                onClick={() => setAmount(preset)}
                className={cn(
                  "tnum min-h-9 rounded-lg border px-3 py-1.5 text-xs font-medium transition-colors",
                  amount === preset
                    ? "border-primary bg-primary-soft text-primary"
                    : "border-line bg-surface text-muted hover:text-ink",
                )}
              >
                ${preset}
              </button>
            ))}
          </div>
          <TextInput
            inputMode="decimal"
            value={amount}
            onChange={(e) => setAmount(e.target.value)}
            trailingSlot={<span className="text-xs font-medium text-muted">{asset.toUpperCase()}</span>}
            required
          />
        </div>

        {validation ? <Banner tone="error">{validation}</Banner> : null}
        {create.error instanceof ApiError ? (
          <Banner tone={create.error.status === 503 ? "info" : "error"}>
            {create.error.status === 503 ? t("topup.evm.unavailable") : create.error.message}
          </Banner>
        ) : null}

        <div>
          <Button type="submit" isLoading={create.isPending}>
            {t("topup.evm.openIntent")}
          </Button>
        </div>
      </form>

      {intent ? (
        <div className="flex flex-col gap-4 rounded-xl border border-line bg-canvas/50 p-4">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div>
              <p className="text-xs font-medium uppercase tracking-wider text-muted">
                {t("topup.evm.sendExact")}
              </p>
              <p className="tnum mt-0.5 text-2xl font-bold text-ink">
                {intent.amountDisplay} {intent.asset.toUpperCase()}
              </p>
            </div>
            <Badge tone="secondary">
              {intent.chain} (ID {intent.chainId})
            </Badge>
          </div>

          <div className="flex flex-col items-start gap-4 sm:flex-row sm:items-center">
            <div className="rounded-lg border border-line bg-white p-2.5">
              <QRCodeSVG value={intent.payTo} size={136} />
            </div>
            <div className="flex min-w-0 flex-1 flex-col gap-2.5 text-xs">
              <div>
                <p className="text-muted">{t("topup.evm.depositAddress")}</p>
                <div className="mt-1 flex items-center gap-2 rounded-md border border-line bg-surface px-2.5 py-1.5">
                  <code className="mono break-all text-xs text-ink">{intent.payTo}</code>
                  <CopyButton value={intent.payTo} className="shrink-0" />
                </div>
              </div>
              <div>
                <p className="text-muted">{t("topup.evm.tokenContract")}</p>
                <code className="mono break-all text-[11px] text-ink">{intent.tokenContract}</code>
              </div>
              <p className="text-muted">
                {t("topup.evm.expiresAt")}: {intent.expiresAt.slice(0, 19).replace("T", " ")} UTC
              </p>
            </div>
          </div>

          {/* Confirmation progress bar */}
          <div className="flex flex-col gap-1.5 border-t border-line pt-3">
            <div className="flex items-center justify-between text-xs">
              <span className="font-medium text-ink">
                {settled
                  ? t("topup.evm.settledTitle")
                  : t("topup.evm.confirmations", { current: confCurrent, required: confRequired })}
              </span>
              <span className="tnum text-muted">
                {confCurrent} / {confRequired}
              </span>
            </div>
            <Progress value={settled ? 100 : confPercent} className="w-full" />
          </div>

          {settled && outcome ? (
            <Banner tone="success">
              <span className="inline-flex items-center gap-1.5">
                <CheckCircle2 className="h-4 w-4" aria-hidden />
                {t("topup.evm.creditedSummary", { amount: intent.amountDisplay, asset: intent.asset.toUpperCase() })}
              </span>
            </Banner>
          ) : (
            <div className="flex flex-col gap-2 sm:flex-row sm:items-end">
              <Field label={t("topup.evm.txHashOptional")} className="flex-1">
                <TextInput
                  className="mono text-xs"
                  placeholder="0x…"
                  value={txHash}
                  onChange={(e) => setTxHash(e.target.value)}
                />
              </Field>
              <Button
                type="button"
                tone="ghost"
                isLoading={confirm.isPending}
                onClick={handleCheckConfirm}
              >
                <RefreshCw className="h-3.5 w-3.5" aria-hidden />
                {t("topup.evm.checkConfirm")}
              </Button>
            </div>
          )}

          {confirm.error instanceof ApiError ? (
            <Banner tone="warn">{confirm.error.message}</Banner>
          ) : null}
        </div>
      ) : null}

      {/* Recent EVM deposit intents */}
      {(deposits.data?.length ?? 0) > 0 ? (
        <div className="flex flex-col gap-2">
          <h3 className="text-sm font-semibold text-ink">{t("topup.evm.recentTitle")}</h3>
          <TableShell
            density="compact"
            sticky={false}
            head={[
              t("topup.evm.colChain"),
              t("common.amount"),
              t("common.status"),
              t("topup.evm.colConfs"),
              t("topup.evm.colCreated"),
            ]}
          >
            {(deposits.data ?? []).map((d) => (
              <tr key={d.depositId}>
                <td>
                  {d.chain} · {d.asset.toUpperCase()}
                </td>
                <Td mono>
                  <Cr minor={d.amountMinor} currency={display} />
                </Td>
                <td>
                  <Badge tone={d.status === "settled" || d.status === "credited" ? "success" : "secondary"}>
                    {d.status}
                  </Badge>
                </td>
                <Td mono>
                  {d.currentConfirmations} / {d.minConfirmations}
                </Td>
                <Td>{d.createdAt.slice(0, 16).replace("T", " ")}</Td>
              </tr>
            ))}
            {(deposits.data?.length ?? 0) === 0 ? (
              <EmptyRows colSpan={5} icon={<Coins />}>
                {t("topup.evm.emptyDeposits")}
              </EmptyRows>
            ) : null}
          </TableShell>
        </div>
      ) : null}
    </div>
  );
}
