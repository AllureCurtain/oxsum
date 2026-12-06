import { Suspense, lazy, useEffect, useRef, useState, type FormEvent, type ReactNode } from "react";
import { useNavigate, useSearchParams } from "react-router-dom";
import { Trans, useTranslation } from "react-i18next";
import { Check, CreditCard, Coins, ShieldCheck, Ticket } from "lucide-react";
import {
  ApiError,
  useAirwallexTopup,
  useBalance,
  useDisplay,
  useHyperswitchTopup,
  useRedeemCode,
  useSolanaConfirm,
  useSolanaDeposits,
  useSolanaRefundAddress,
  useSolanaTopup,
  useStripeTopup,
  type SolanaExceptionDeposit,
  type SolanaIntent,
} from "../api/hooks";
import { useCreateOrder } from "../api/hooks/orders";
import { useCollectionTerms } from "../api/hooks/collection";
import { useCheckoutChoice } from "../components/checkout-choice";
import { EvmDirectPay } from "../components/EvmDirectPay";
import { Badge } from "../components/ui";
import { cn } from "../lib/utils";
import { isSolanaAddress } from "../lib/solana";
import { Button } from "../components/ui";
import { TextInput } from "../components/ui";
import {
  Tabs,
  TabsContent,
  TabsList,
  TabsTrigger,
} from "../components/ui";
import { CodeBlock } from "../components/ui";
import { Banner, Card, Cr, Field, StatChip, credits, creditsWithDisplay } from "../components/ui";
import { QRCodeSVG } from "qrcode.react";
import { decimalMinor } from "../lib/money";
import { baseUnitsDecimal, solanaClusterName, solanaPayUrl } from "../lib/solanaPay";
import {
  solanaCountdown,
  solanaExpired,
  solanaStatus,
  solanaUrgent,
  type SolanaStatusLine,
} from "../lib/solanaStatus";

/** The consequence line a consequential form owes its submit button — what
 *  pressing it actually does, stated plainly before the commit. */
function Consequence({ children }: { children: ReactNode }) {
  return <p className="text-xs text-muted">{children}</p>;
}

function ReceiptView({ receipt }: { receipt: { entryId: string; contentHash: string; isNew: boolean } }) {
  const { t } = useTranslation();
  return (
    <div className="flex flex-col gap-2">
      <Banner tone="success">
        {receipt.isNew ? t("topup.credited") : t("topup.receiptReplays")}
      </Banner>
      <CodeBlock
        code={JSON.stringify(receipt, null, 2)}
        language="json"
      />
      <p className="text-xs text-muted">
        <Trans
          i18nKey="topup.keepContentHash"
          components={{ code: <code className="mono" /> }}
        />
      </p>
    </div>
  );
}

/**
 * The shared amount→minor→submit rail every hosted/recorded payment rides.
 * Each rail supplies its mutation hook, its consequence copy, and — for the
 * hosted rails — the success handler that redirects to checkout. Hyperswitch
 * is the exception: its SDK-mount lifecycle is genuinely distinct, so it
 * keeps its own component below.
 */
function AmountRail<TData>(props: {
  intro: string;
  consequence: (amount: string) => ReactNode;
  submitLabel: string;
  loadingText: string;
  mutation: { mutate: (minor: number, opts?: { onSuccess?: (data: TData) => void }) => void; isPending: boolean; error: Error | null; data: TData | undefined };
  onSuccess?: (data: TData) => void;
  renderSuccess?: (data: TData) => ReactNode;
  renderError?: (error: ApiError) => ReactNode;
}) {
  const { mutation } = props;
  const { t } = useTranslation();
  const [amount, setAmount] = useState("");
  const submit = (e: FormEvent) => {
    e.preventDefault();
    const minor = decimalMinor(amount, 6);
    if (minor !== null) {
      mutation.mutate(minor, props.onSuccess ? { onSuccess: props.onSuccess } : undefined);
    }
  };
  return (
    <form className="flex flex-col gap-3" onSubmit={submit}>
      <p className="text-sm text-muted">{props.intro}</p>
      <Field label={t("topup.amountCredits")}>
        <TextInput
          type="number"
          step="any"
          value={amount}
          onChange={(e) => setAmount(e.target.value)}
          min="0.000001"
          trailingSlot={<span className="text-xs text-muted-foreground">cr</span>}
          required
        />
      </Field>
      <Consequence>{props.consequence(amount)}</Consequence>
      <Button type="submit" isLoading={mutation.isPending} loadingText={props.loadingText}>
        {props.submitLabel}
      </Button>
      {mutation.error instanceof ApiError
        ? (props.renderError?.(mutation.error) ?? <Banner tone="error">{mutation.error.message}</Banner>)
        : null}
      {mutation.data && props.renderSuccess ? props.renderSuccess(mutation.data) : null}
    </form>
  );
}

function StripeRail() {
  const { t } = useTranslation();
  const stripe = useStripeTopup();
  return (
    <AmountRail
      intro={t("topup.stripeIntro")}
      consequence={() => <>{t("topup.stripeConsequence")}</>}
      submitLabel={t("topup.payStripe")}
      loadingText={t("topup.openingCheckout")}
      mutation={stripe}
      onSuccess={(res) => {
        window.location.href = res.checkoutUrl;
      }}
      renderError={(error) => (
        <Banner tone="error">
          {error.status === 503 ? t("topup.noStripeRail") : error.message}
        </Banner>
      )}
    />
  );
}

function AirwallexRail() {
  const { t } = useTranslation();
  const airwallex = useAirwallexTopup();
  return (
    <AmountRail
      intro={t("topup.airwallexIntro")}
      consequence={() => <>{t("topup.airwallexConsequence")}</>}
      submitLabel={t("topup.payAirwallex")}
      loadingText={t("topup.openingPayment")}
      mutation={airwallex}
      onSuccess={(res) => {
        window.location.href = res.checkoutUrl;
      }}
      renderError={(error) => (
        <Banner tone="error">
          {error.status === 503 ? t("topup.noAirwallexRail") : error.message}
        </Banner>
      )}
    />
  );
}

// The switch's browser SDK (issue #320): HyperLoader.js installs `window.Hyper`,
// the factory the Unified Checkout is mounted through. The script lives on the
// switch's own SDK origin — never on this dashboard's bundle — and only ever
// loads on this page; the bill page stays third-party-script-free.
interface HyperElement {
  mount(selector: string): void;
  unmount(): void;
  on?(event: string, handler: (payload: unknown) => void): void;
}
interface HyperElements {
  create(componentType: "payment", options?: Record<string, unknown>): HyperElement;
}
interface HyperInstance {
  elements(options: { clientSecret: string }): HyperElements;
}
declare global {
  interface Window {
    Hyper?: (publishableKey: string, options?: Record<string, unknown>) => HyperInstance;
  }
}

const hyperScriptByOrigin = new Map<string, Promise<void>>();

function loadHyper(sdkUrl: string): Promise<void> {
  const origin = sdkUrl.replace(/\/+$/, "");
  const cached = hyperScriptByOrigin.get(origin);
  if (cached) return cached;
  const promise = new Promise<void>((resolve, reject) => {
    const script = document.createElement("script");
    script.src = `${origin}/HyperLoader.js`;
    script.async = true;
    script.onload = () => {
      if (window.Hyper) resolve();
      else reject(new Error("HyperLoader.js did not expose window.Hyper"));
    };
    script.onerror = () => reject(new Error(`could not load the switch SDK from ${origin}`));
    document.head.appendChild(script);
  });
  hyperScriptByOrigin.set(origin, promise);
  return promise;
}

function HyperswitchRail() {
  const { t } = useTranslation();
  const hyperswitch = useHyperswitchTopup();
  const [amount, setAmount] = useState("");
  const [stage, setStage] = useState<"idle" | "mounting" | "mounted" | "failed">("idle");
  const [mountError, setMountError] = useState<string | null>(null);
  const mountRef = useRef<HTMLDivElement>(null);
  const elementRef = useRef<HyperElement | null>(null);

  // Mount Unified Checkout as soon as the intent's handles land: the SDK
  // script loads from the origin the server named, then the payment element
  // binds to the div below. The element owns the redirect — confirm returns
  // to this page on `?hyperswitch=return`.
  useEffect(() => {
    const intent = hyperswitch.data;
    if (!intent || !mountRef.current) return;
    let cancelled = false;
    void (async () => {
      try {
        await loadHyper(intent.sdkUrl);
        if (cancelled || !mountRef.current || !window.Hyper) return;
        const hyper = window.Hyper(intent.publishableKey, {});
        const elements = hyper.elements({ clientSecret: intent.clientSecret });
        const element = elements.create("payment", {});
        element.mount("#hyperswitch-checkout");
        elementRef.current = element;
        if (!cancelled) setStage("mounted");
      } catch (error) {
        if (!cancelled) {
          setMountError(error instanceof Error ? error.message : t("topup.mountError"));
          setStage("failed");
        }
      }
    })();
    return () => {
      cancelled = true;
      // A fresh intent replaces the element: unmount the old iframe so the
      // div is empty for the new mount.
      elementRef.current?.unmount();
      elementRef.current = null;
    };
  }, [hyperswitch.data]);

  const submit = (e: FormEvent) => {
    e.preventDefault();
    const minor = decimalMinor(amount, 6);
    if (minor === null) return;
    setMountError(null);
    setStage("mounting");
    hyperswitch.mutate(minor, {
      onError: () => setStage("idle"),
    });
  };

  const reset = () => {
    elementRef.current?.unmount();
    elementRef.current = null;
    hyperswitch.reset();
    setStage("idle");
    setMountError(null);
  };

  return (
    <div className="flex flex-col gap-3">
      <form className="flex flex-col gap-3" onSubmit={submit}>
        <p className="text-sm text-muted">{t("topup.hyperswitchIntro")}</p>
        <Field label={t("topup.amountCredits")}>
          <TextInput
            type="number"
            step="any"
            value={amount}
            onChange={(e) => setAmount(e.target.value)}
            min="0.000001"
            trailingSlot={<span className="text-xs text-muted-foreground">cr</span>}
            required
            disabled={stage === "mounting" || stage === "mounted"}
          />
        </Field>
        {stage !== "mounted" ? (
          <>
            <Consequence>{t("topup.hyperswitchConsequence")}</Consequence>
            <Button
              type="submit"
              isLoading={hyperswitch.isPending || stage === "mounting"}
              loadingText={t("topup.loadingCheckout")}
            >
              {t("topup.payHyperswitch")}
            </Button>
            {stage === "mounting" ? (
              <p className="text-xs text-muted" role="status">{t("topup.loadingSecure")}</p>
            ) : null}
            {stage === "failed" ? (
              <Banner tone="error">{t("topup.checkoutFailed")}</Banner>
            ) : null}
          </>
        ) : null}
        {hyperswitch.error instanceof ApiError ? (
          <Banner tone="error">
            {hyperswitch.error.status === 503
              ? t("topup.noHyperswitchRail")
              : hyperswitch.error.message}
          </Banner>
        ) : null}
        {mountError ? <Banner tone="error">{mountError}</Banner> : null}
      </form>
      {/* The checkout owns everything under this node once mounted. */}
      <div id="hyperswitch-checkout" ref={mountRef} />
      {stage === "mounted" ? (
        <div className="flex flex-col gap-2">
          <p className="text-xs text-muted">{t("topup.finishPayment")}</p>
          <button
            type="button"
            className="self-start text-xs text-muted underline underline-offset-2"
            onClick={reset}
          >
            {t("topup.startOver")}
          </button>
        </div>
      ) : null}
    </div>
  );
}

/** One copy-able row of the transfer terms the opened intent names. */
function IntentField({ label, value }: { label: string; value: string }) {
  const { t } = useTranslation();
  const [copied, setCopied] = useState(false);
  return (
    <div className="flex flex-col gap-1">
      <span className="text-[11px] font-medium uppercase tracking-wider text-muted">{label}</span>
      <div className="flex items-center gap-2">
        <code className="mono flex-1 break-all rounded border border-line bg-surface px-2 py-1.5 text-xs">
          {value}
        </code>
        <button
          type="button"
          className="shrink-0 text-xs text-muted underline underline-offset-2"
          onClick={() => {
            void navigator.clipboard?.writeText(value).then(() => {
              setCopied(true);
              setTimeout(() => setCopied(false), 1500);
            });
          }}
        >
          {copied ? t("topup.copied") : t("topup.copy")}
        </button>
      </div>
    </div>
  );
}

// The wallet-adapter pay button (issue #1147) mounts only while an intent
// stands open, and its chunk — web3.js plus the adapter stack — is what the
// `lazy()` boundary keeps out of every non-Solana top-up. A browser with no
// injected wallet renders the component's one-line hint and falls back to the
// QR/manual path unchanged; `null` fallback keeps the suspense quiet while
// the chunk lands.
const SolanaWalletPay = lazy(() => import("../components/SolanaWalletPay"));

/**
 * The Solana Pay block (issue #1141): the opened intent as a scan-able
 * `solana:` transfer-request URL plus a copyable link — the fast path for a
 * wallet that reads QR. The manual `payTo`/amount/`reference` fields stay as
 * the fallback a wallet that cannot scan still needs. `spl-token` rides the
 * same URL the moment the intent names a mint, so #1140's `asset` field slots
 * in without a rewrite. Issue #1147's adapter button sits above the QR for a
 * browser that carries an injected wallet — one click replaces the scan.
 */
function SolanaPayBlock({ intent, onWalletSent }: { intent: SolanaIntent; onWalletSent: (signature: string) => void }) {
  const { t } = useTranslation();
  const url = solanaPayUrl({
    recipient: intent.payTo,
    baseUnits: intent.amountLamports,
    assetDecimals: intent.assetDecimals,
    reference: intent.reference,
    splToken: intent.splToken,
    cluster: intent.cluster,
    label: t("topup.solanaPayLabel"),
    memo: intent.depositId,
  });
  return (
    <div className="flex flex-col items-start gap-2">
      <Suspense fallback={null}>
        <SolanaWalletPay intent={intent} onSent={onWalletSent} />
      </Suspense>
      {url === null ? null : (
        <>
      <p className="text-xs font-medium text-ink">{t("topup.solanaPayScan")}</p>
      <div className="rounded border border-line bg-surface p-3">
        {/* A wallet's camera needs the QR's own quiet zone on a light pad —
            `bgColor`/`fgColor` pin the contrast the scan requires, never a
            palette token that could shift under it. */}
        <QRCodeSVG
          value={url}
          size={168}
          bgColor="#ffffff"
          fgColor="#121a2b"
          level="M"
          title={t("topup.solanaPayScan")}
        />
      </div>
      <p className="text-xs text-muted">{t("topup.solanaPayOrCopy")}</p>
      <IntentField label={t("topup.solanaPayWith")} value={url} />
      <p className="text-[11px] font-medium uppercase tracking-wider text-muted">
        {t("topup.solanaManualTitle")}
      </p>
        </>
      )}
    </div>
  );
}

/** The locked terms as a human amount — "5.00 USDC" — from the intent's own
 * `amountLamports`/`assetDecimals`/`asset`, never a float. `baseUnitsDecimal`
 * strips trailing zeros, so the display pads the fraction back to at least
 * two places for an amount that reads like money. */
function solanaLockedAmount(intent: SolanaIntent): string | null {
  const decimal = baseUnitsDecimal(intent.amountLamports, intent.assetDecimals);
  if (decimal === null) return null;
  const padded = decimal.includes(".")
    ? decimal.replace(/(\.\d)$/, "$10")
    : `${decimal}.00`;
  const asset = (intent.asset ?? (intent.splToken ? "" : "SOL")).toUpperCase();
  return asset === "" ? padded : `${padded} ${asset}`;
}

/** The countdown to `expiresAt`, ticking once a second; under
 * `SOLANA_URGENT_SECS` it turns danger — and at zero it is what flips the
 * panel to the expired state. */
function SolanaCountdown({ expiresAt, now }: { expiresAt: string; now: number }) {
  const { t } = useTranslation();
  const remaining = solanaCountdown(expiresAt, now);
  if (remaining === null) {
    return (
      <p className="text-xs text-muted">
        {t("topup.solanaExpires", { at: new Date(expiresAt).toLocaleTimeString() })}
      </p>
    );
  }
  return (
    <p className="text-xs text-muted">
      {t("topup.solanaExpiresIn")}{" "}
      <span
        className={`mono tnum ${solanaUrgent(expiresAt, now) ? "font-semibold text-danger" : "text-ink"}`}
      >
        {remaining}
      </span>
    </p>
  );
}

/**
 * The status line the open intent's poll arrives at (issue #1148). Priority:
 * the confirm mutation's own answer (a receipt is `credited`; its error maps
 * through `solanaStatus`), then the balance watcher's bump (the 15 s server
 * poll credited it — the same success a manual confirm shows), then the
 * countdown's expiry, then "waiting". A confirm `404` maps to `settling` —
 * the poll-race the issue calls out — and stays informational unless the
 * balance never moved.
 */
function solanaPanelLine(input: {
  credited: boolean;
  receipt: boolean;
  confirmError: ApiError | null;
  expired: boolean;
}): SolanaStatusLine {
  if (input.receipt || input.credited) {
    return solanaStatus({ status: 200 });
  }
  if (input.confirmError) {
    return solanaStatus({
      status: input.confirmError.status,
      code: input.confirmError.code,
      message: input.confirmError.message,
      expired: input.expired,
    });
  }
  if (input.expired) {
    return solanaStatus({ expired: true });
  }
  return solanaStatus({ status: undefined });
}

/**
 * The Solana rail (issue #1117): open an intent, the wallet pays `payTo` the
 * `amountLamports` of the locked `asset` carrying `reference` as a read-only
 * marker, then either "I've sent it" confirms on demand or the 15 s poll
 * credits it automatically. While the intent stands open the page polls the
 * confirm endpoint every 8 s (issue #1148) — the same answer the button
 * reads, so a found transfer surfaces without a click — and watches the
 * balance on its own 4 s cadence for the credit the server poll may land
 * first. The chain is the source of truth: the caller pastes nothing but
 * the intent's own `reference`.
 */
function SolanaRail() {
  const { t } = useTranslation();
  const intent = useSolanaTopup();
  const confirm = useSolanaConfirm();
  const balance = useBalance({ refetchInterval: 4_000 });
  const [amount, setAmount] = useState("");
  const baselineRef = useRef<number | null>(null);
  const [now, setNow] = useState(() => Date.now());

  const opened: SolanaIntent | undefined = intent.data;
  const expired = opened !== undefined && solanaExpired(opened.expiresAt, now);
  const credited =
    opened !== undefined &&
    baselineRef.current !== null &&
    balance.data !== undefined &&
    balance.data.availableMinor > baselineRef.current;

  // The countdown's heartbeat — it runs only while an intent stands open,
  // and stops by itself once `expiresAt` passes.
  useEffect(() => {
    if (opened === undefined) return;
    const tick = setInterval(() => setNow(Date.now()), 1_000);
    return () => clearInterval(tick);
  }, [opened === undefined]);

  // The intent's status poll (issue #1148): while it stands unpaid and
  // unexpired, ask the confirm endpoint every 8 s — under the 10 s ceiling
  // the issue sets, and cheaper than the 15 s server poll is slow. Each
  // answer feeds the status line: 403/404 keep waiting, 409 names the
  // exception, a receipt credits. The poll stops the moment anything
  // terminal answers — the `confirm` mutation's settled `data`/`error`
  // state is the same signal the button shows. #1142's deposits list plugs
  // in here: a queue row for this intent's `reference` would feed
  // `solanaStatus({code: row.status})` the same mapping.
  useEffect(() => {
    if (opened === undefined || expired || credited || confirm.data !== undefined) return;
    // An exception already named is terminal — no re-asking.
    if (confirm.error instanceof ApiError && confirm.error.status === 409) return;
    const poll = setInterval(() => {
      if (!confirm.isPending) confirm.mutate(opened.reference);
    }, 8_000);
    return () => clearInterval(poll);
  }, [opened === undefined, opened?.reference, expired, credited, confirm.data !== undefined, confirm.error]);

  const submit = (e: FormEvent) => {
    e.preventDefault();
    const minor = decimalMinor(amount, 6);
    if (minor === null) return;
    baselineRef.current = balance.data?.availableMinor ?? null;
    confirm.reset();
    setNow(Date.now());
    intent.mutate(minor);
  };

  const reset = () => {
    intent.reset();
    confirm.reset();
  };

  const line = solanaPanelLine({
    credited,
    receipt: confirm.data !== undefined,
    confirmError: confirm.error instanceof ApiError ? confirm.error : null,
    expired,
  });

  return (
    <div className="flex flex-col gap-3">
      <form className="flex flex-col gap-3" onSubmit={submit}>
        <p className="text-sm text-muted">{t("topup.solanaIntro")}</p>
        <Field label={t("topup.amountCredits")}>
          <TextInput
            type="number"
            step="any"
            value={amount}
            onChange={(e) => setAmount(e.target.value)}
            min="0.000001"
            trailingSlot={<span className="text-xs text-muted-foreground">cr</span>}
            required
            disabled={opened !== undefined}
          />
        </Field>
        {opened === undefined ? (
          <>
            <Consequence>{t("topup.solanaConsequence")}</Consequence>
            <Button type="submit" isLoading={intent.isPending} loadingText={t("topup.solanaOpening")}>
              {t("topup.solanaOpen")}
            </Button>
          </>
        ) : null}
        {intent.error instanceof ApiError ? (
          <Banner tone="error">
            {intent.error.status === 503 ? t("topup.noSolanaRail") : intent.error.message}
          </Banner>
        ) : null}
      </form>

      {opened ? (
        <div className="flex flex-col gap-3 rounded border border-line bg-surface-raised p-3">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <p className="text-sm text-ink">
              {opened.splToken
                ? t("topup.solanaSendSpl", {
                    asset: solanaLockedAmount(opened) ?? String(opened.amountLamports),
                  })
                : t("topup.solanaSendSol", {
                    amount: solanaLockedAmount(opened) ?? String(opened.amountLamports),
                  })}
            </p>
            <SolanaCountdown expiresAt={opened.expiresAt} now={now} />
          </div>
          {/* The network the intent pays on, named plainly (issue #1181):
              Solana addresses are identical across clusters, so "devnet"
              here is the customer's proof the payment is test money. */}
          <p className="text-xs text-muted">
            {t("topup.solanaNetwork", { network: solanaClusterName(opened.cluster) })}
          </p>
          <SolanaPayBlock
            intent={opened}
            onWalletSent={() => {
              // The wallet's signature landed — re-ask the confirm endpoint the
              // same way "I've sent it" does, so the status line and the poll
              // pick the transfer up on the existing path.
              if (!confirm.isPending) confirm.mutate(opened.reference);
            }}
          />
          <IntentField label={t("topup.solanaPayTo")} value={opened.payTo} />
          <IntentField
            label={t("topup.solanaLockedAmount")}
            value={solanaLockedAmount(opened) ?? String(opened.amountLamports)}
          />
          <IntentField label={t("topup.solanaReference")} value={opened.reference} />
          {opened.splToken ? (
            <IntentField label={t("topup.solanaSplToken")} value={opened.splToken} />
          ) : null}
          {/* The status line reads the poll's answer; an `exception` phase
              keeps the server's own message because no canned copy names it. */}
          <Banner tone={line.tone} role="status">
            {line.phase === "exception" && confirm.error instanceof ApiError
              ? confirm.error.message
              : t(line.key)}
          </Banner>
          {line.phase === "expired" ? (
            <div className="flex items-center gap-3">
              <Button type="button" onClick={reset}>
                {t("topup.solanaNewIntent")}
              </Button>
            </div>
          ) : (
            <div className="flex items-center gap-3">
              <Button
                type="button"
                onClick={() => confirm.mutate(opened.reference)}
                isLoading={confirm.isPending}
                loadingText={t("topup.solanaVerifying")}
                disabled={line.phase === "credited"}
              >
                {t("topup.solanaConfirm")}
              </Button>
              <button
                type="button"
                className="text-xs text-muted underline underline-offset-2"
                onClick={reset}
              >
                {t("topup.startOver")}
              </button>
            </div>
          )}
          {confirm.data ? <ReceiptView receipt={confirm.data} /> : null}
        </div>
      ) : null}

      <SolanaExceptionsPanel />
    </div>
  );
}

/**
 * The customer's side of the solana exception queue (issue #1142): their own
 * deposits the rail marked — `underpaid`, `overpaid`, `late`, `flagged` —
 * and the pull-payment refund's `refund_pending` state, where the form below
 * collects the base58 address the multisig payout will send to. The rail
 * never derives the payer: the customer names where the money goes, before
 * the operator's approval freezes it.
 */
function SolanaExceptionsPanel() {
  const { t } = useTranslation();
  const deposits = useSolanaDeposits();
  const rows = deposits.data ?? [];
  if (rows.length === 0) {
    return null;
  }
  return (
    <div className="flex flex-col gap-3 rounded border border-line bg-surface-raised p-3">
      <p className="text-sm font-medium text-ink">{t("topup.solanaExceptionsTitle")}</p>
      {rows.map((d) => (
        <SolanaExceptionRow key={d.depositId} deposit={d} />
      ))}
    </div>
  );
}

function SolanaExceptionRow({ deposit }: { deposit: SolanaExceptionDeposit }) {
  const { t } = useTranslation();
  const refundAddress = useSolanaRefundAddress();
  const [address, setAddress] = useState("");
  const awaitingAddress = deposit.status === "refund_pending" && !deposit.refund?.approvedAt;
  const addressBad = address.trim() !== "" && !isSolanaAddress(address);
  return (
    <div className="flex flex-col gap-2 rounded border border-line bg-surface p-3">
      <div className="flex items-center justify-between gap-3">
        <div className="flex flex-col gap-0.5">
          <span className="text-sm text-ink">
            {t(`topup.solanaStatus.${deposit.status}`, { defaultValue: deposit.status })}
            {deposit.asset ? (
              <span className="ml-2 text-xs uppercase text-muted">{deposit.asset}</span>
            ) : null}
          </span>
          <span className="text-xs text-muted">
            {deposit.signature ? (
              <code className="mono break-all">{deposit.signature}</code>
            ) : (
              deposit.paymentRef
            )}
          </span>
        </div>
        <span className="mono text-xs text-muted">{deposit.createdAt.slice(0, 10)}</span>
      </div>
      {deposit.refund?.reason ? (
        <p className="text-xs text-muted">
          {t("topup.solanaRefundReason", { reason: deposit.refund.reason })}
        </p>
      ) : null}
      {awaitingAddress ? (
        <form
          className="flex flex-col gap-2"
          onSubmit={(e) => {
            e.preventDefault();
            if (!isSolanaAddress(address)) return;
            refundAddress.mutate({ depositId: deposit.depositId, address: address.trim() });
          }}
        >
          <Field label={t("topup.solanaRefundAddress")} hint={t("topup.solanaRefundAddressHint")}>
            <TextInput
              value={address}
              className="mono"
              onChange={(e) => setAddress(e.target.value)}
              required
            />
          </Field>
          {addressBad ? (
            <Banner tone="error">{t("topup.solanaRefundAddressBad")}</Banner>
          ) : null}
          <Button
            type="submit"
            isLoading={refundAddress.isPending}
            disabled={!isSolanaAddress(address)}
          >
            {t("topup.solanaRefundAddressSubmit")}
          </Button>
          {refundAddress.error instanceof ApiError ? (
            <Banner tone="error">{refundAddress.error.message}</Banner>
          ) : null}
        </form>
      ) : null}
      {deposit.status === "refund_pending" && deposit.refund?.approvedAt ? (
        <Banner tone="info">{t("topup.solanaRefundApproved")}</Banner>
      ) : null}
      {deposit.status === "refunded" ? (
        <Banner tone="success">
          {t("topup.solanaRefunded", { signature: deposit.refundSignature ?? "" })}
        </Banner>
      ) : null}
    </div>
  );
}

function RedeemRail() {
  const { t } = useTranslation();
  const redeem = useRedeemCode();
  const display = useDisplay();
  const [code, setCode] = useState("");
  const submit = (e: FormEvent) => {
    e.preventDefault();
    if (code.trim() !== "") redeem.mutate(code.trim());
  };
  return (
    <form className="flex flex-col gap-3" onSubmit={submit}>
      <p className="text-sm text-muted">
        <Trans
          i18nKey="topup.redeemIntro"
          components={{ code: <code className="mono" /> }}
        />
      </p>
      <Field label={t("topup.redemptionCode")}>
        <TextInput
          value={code}
          onChange={(e) => setCode(e.target.value)}
          placeholder="oxr-…"
          className="mono"
          required
        />
      </Field>
      <Consequence>{t("topup.redeemConsequence")}</Consequence>
      <Button type="submit" isLoading={redeem.isPending} loadingText={t("topup.claiming")}>
        {t("topup.redeemCode")}
      </Button>
      {redeem.error instanceof ApiError ? <Banner tone="error">{redeem.error.message}</Banner> : null}
      {redeem.data ? (
        <div className="flex flex-col gap-2">
          <Banner tone="success">
            {t("topup.creditedAmount", {
              amount: creditsWithDisplay(redeem.data.amountMinor, display),
            })}
          </Banner>
          <ReceiptView receipt={redeem.data} />
        </div>
      ) : null}
    </form>
  );
}

// Where a returning payer lands (`?hyperswitch=return`, set as the payment's
// return_url): the webhook may not have landed yet, so the balance is polled
// until the credit shows — success, cancel and failure all redirect here, so
// the poll is what tells them apart.
function HyperswitchReturn({ baseline }: { baseline: number | null }) {
  const { t } = useTranslation();
  const balance = useBalance({ refetchInterval: 2_000 });
  const [timedOut, setTimedOut] = useState(false);
  useEffect(() => {
    const timer = setTimeout(() => setTimedOut(true), 60_000);
    return () => clearTimeout(timer);
  }, []);
  if (baseline !== null && balance.data && balance.data.availableMinor > baseline) {
    return (
      <Banner tone="success">
        {t("topup.paymentConfirmed", {
          amount: creditsWithDisplay(balance.data.availableMinor - baseline, null),
        })}
      </Banner>
    );
  }
  if (timedOut) {
    return <Banner tone="error">{t("topup.paymentTimeout")}</Banner>;
  }
  return <Banner tone="info">{t("topup.paymentWaiting")}</Banner>;
}

const UNIFIED_PRESETS = ["10", "25", "50", "100"] as const;

function estimateCreditsMinor(fiatMinor: number, ratePerCredit: string | undefined): number | null {
  if (!ratePerCredit || !/^\d+(?:\.\d{1,8})?$/.test(ratePerCredit)) return null;
  const [w, f = ""] = ratePerCredit.split(".");
  const denom = 100n * BigInt(w + f);
  if (denom === 0n) return null;
  const num = BigInt(fiatMinor) * 1_000_000n * 10n ** BigInt(f.length);
  const est = num / denom;
  return est <= BigInt(Number.MAX_SAFE_INTEGER) ? Number(est) : null;
}

function railMetaKey(rail: string): string {
  switch (rail) {
    case "creem":
      return "creem";
    case "dodo":
      return "dodo";
    case "epay":
      return "epay";
    case "stripe":
      return "stripe";
    case "nowpayments":
      return "nowpayments";
    case "airwallex":
      return "airwallex";
    case "hyperswitch":
      return "hyperswitch";
    default:
      return "other";
  }
}

function UnifiedCheckoutRail() {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const checkout = useCheckoutChoice();
  const terms = useCollectionTerms();
  const create = useCreateOrder();
  const display = useDisplay();

  const [amount, setAmount] = useState("25");
  const [validation, setValidation] = useState<string | null>(null);
  const intentRef = useRef<{ payload: string; key: string } | null>(null);

  const currency = terms.data?.currency?.code ?? "USD";
  const minor = decimalMinor(amount, 2);
  const estCredits = minor != null ? estimateCreditsMinor(minor, terms.data?.currency?.ratePerCredit) : null;
  const availableRoutes = (checkout.query.data ?? []).filter((r) => r.available);

  function submit(e: FormEvent) {
    e.preventDefault();
    setValidation(null);
    if (!terms.data?.ready) {
      setValidation(t("orders.collectionNotConfigured"));
      return;
    }
    if (minor == null || minor <= 0) {
      setValidation(t("topup.unified.invalidAmount"));
      return;
    }
    if (!checkout.choice) {
      setValidation(t("topup.unified.selectMethod"));
      return;
    }
    const body = {
      ...checkout.choice,
      purpose: "walletTopup" as const,
      displayAmountMinor: minor,
      displayCurrency: currency,
      expectedCollectionRevision: terms.data.revision,
    };
    const serialized = JSON.stringify(body);
    if (intentRef.current?.payload !== serialized) {
      intentRef.current = { payload: serialized, key: crypto.randomUUID() };
    }
    create.mutate(
      { ...body, idempotencyKey: intentRef.current.key },
      {
        onSuccess: (result) => {
          intentRef.current = null;
          if (result.checkoutUrl && !result.clientSecret) {
            window.location.assign(result.checkoutUrl);
          } else {
            navigate(`/orders/${result.order.orderId}`);
          }
        },
      },
    );
  }

  return (
    <form className="flex flex-col gap-5" onSubmit={submit}>
      <p className="text-sm text-muted">{t("topup.unified.intro")}</p>

      {/* Preset amount chips + custom input */}
      <div className="flex flex-col gap-2">
        <span className="text-xs font-medium text-muted">
          {t("topup.unified.amountLabel", { currency })}
        </span>
        <div className="flex flex-wrap gap-2">
          {UNIFIED_PRESETS.map((preset) => (
            <button
              key={preset}
              type="button"
              onClick={() => {
                intentRef.current = null;
                setAmount(preset);
              }}
              className={cn(
                "tnum min-h-9 rounded-lg border px-3.5 py-1.5 text-xs font-medium transition-colors",
                amount === preset
                  ? "border-primary bg-primary-soft text-primary"
                  : "border-line bg-surface text-muted hover:text-ink",
              )}
            >
              {preset} {currency}
            </button>
          ))}
        </div>
        <TextInput
          inputMode="decimal"
          value={amount}
          onChange={(e) => {
            intentRef.current = null;
            setAmount(e.target.value);
          }}
          trailingSlot={<span className="text-xs font-medium text-muted">{currency}</span>}
          required
        />
        {estCredits != null ? (
          <p className="text-xs text-muted">
            {t("topup.unified.creditPreview")}:{" "}
            <Cr minor={estCredits} currency={display} />
          </p>
        ) : null}
      </div>

      {/* Payment method cards */}
      <div className="flex flex-col gap-2">
        <span className="text-xs font-medium text-muted">{t("topup.unified.methodsLabel")}</span>
        {checkout.query.isLoading ? (
          <p className="text-xs text-muted">{t("common.loading")}</p>
        ) : availableRoutes.length === 0 ? (
          <Banner tone="info">{t("topup.unified.noHostedMethods")}</Banner>
        ) : (
          <div className="grid grid-cols-1 gap-2.5 sm:grid-cols-2">
            {availableRoutes.map((route) => {
              const id = checkout.identity(route);
              const selected =
                checkout.selected != null && checkout.identity(checkout.selected) === id;
              const key = railMetaKey(route.rail);
              return (
                <button
                  key={id}
                  type="button"
                  aria-pressed={selected}
                  onClick={() => {
                    intentRef.current = null;
                    checkout.setSelected(route);
                  }}
                  className={cn(
                    "flex items-start justify-between gap-3 rounded-xl border p-3.5 text-left transition-colors",
                    selected
                      ? "border-primary bg-primary-soft/60 ring-1 ring-primary/30"
                      : "border-line bg-surface hover:bg-canvas/60",
                  )}
                >
                  <div className="min-w-0">
                    <div className="flex flex-wrap items-center gap-1.5">
                      <CreditCard className="h-4 w-4 text-primary" aria-hidden />
                      <span className="text-sm font-semibold text-ink">
                        {t(`topup.unified.railTitles.${key}`)}
                      </span>
                      <Badge tone="secondary">
                        {t(`topup.unified.railTags.${key}`)}
                      </Badge>
                    </div>
                    <p className="mt-1 text-xs text-muted">
                      {route.name ?? route.rail} · {t(`biz.merchant.${route.mode ?? "live"}`)}
                    </p>
                  </div>
                  {selected ? (
                    <Check className="mt-0.5 h-4 w-4 shrink-0 text-primary" aria-hidden />
                  ) : null}
                </button>
              );
            })}
          </div>
        )}
      </div>

      {validation ? <Banner tone="error">{validation}</Banner> : null}
      {create.error instanceof ApiError ? (
        <Banner tone="error">{create.error.message}</Banner>
      ) : null}

      <Consequence>{t("topup.unified.consequence")}</Consequence>
      <div>
        <Button
          type="submit"
          isLoading={create.isPending}
          disabled={availableRoutes.length === 0 || !terms.data?.ready}
        >
          {t("topup.unified.payNow")}
        </Button>
      </div>
    </form>
  );
}

export function Topup() {
  const { t } = useTranslation();
  const balance = useBalance();
  const display = useDisplay();
  const [params, setParams] = useSearchParams();
  const returned = params.get("hyperswitch") === "return";
  const [cryptoTab, setCryptoTab] = useState<"evm" | "solana">("evm");
  // Snapshot the balance the first time a return is seen: the credit showing
  // above it is what "confirmed" means. A user who already had balance never
  // sees a false success — only a real increase counts.
  const baselineRef = useRef<number | null>(null);
  useEffect(() => {
    if (returned && balance.data && baselineRef.current === null) {
      baselineRef.current = balance.data.availableMinor;
    }
  }, [returned, balance.data]);
  return (
    <div className="flex flex-col gap-6">
      <h1 className="text-2xl font-bold">{t("topup.title")}</h1>
      <Card title={t("topup.balance")}>
        <div className="flex flex-wrap items-center gap-x-12 gap-y-4">
          <div>
            <p className="text-[11px] font-medium uppercase tracking-wider text-muted">
              {t("topup.available")}
            </p>
            <p className="mt-1 text-3xl font-bold tabular-nums tracking-tight text-ink">
              {balance.data ? <Cr minor={balance.data.availableMinor} currency={display} /> : "…"}
            </p>
            {display && balance.data ? (
              <p className="mt-0.5 text-xs text-muted">
                ≈ {creditsWithDisplay(balance.data.availableMinor, display)}
              </p>
            ) : null}
          </div>
          <StatChip
            label={t("topup.inFlight")}
            value={balance.data ? <Cr minor={balance.data.reservedMinor} currency={display} /> : "…"}
            hint={t("topup.frozenHint")}
          />
          <StatChip
            label={t("topup.spentThisMonth")}
            value={balance.data ? <Cr minor={balance.data.spentThisMonthMinor} currency={display} /> : "…"}
          />
          <StatChip
            label={t("topup.creditLine")}
            value={
              balance.data && balance.data.creditLimitMinor > 0
                ? `${credits(balance.data.creditUsedMinor)} / ${credits(balance.data.creditLimitMinor)}`
                : "—"
            }
            hint={
              balance.data && balance.data.creditLimitMinor > 0
                ? t("topup.crDrawn")
                : t("topup.noLine")
            }
          />
        </div>
      </Card>
      {returned ? (
        <div className="flex flex-col gap-2">
          <HyperswitchReturn baseline={baselineRef.current} />
          <button
            type="button"
            className="self-start text-xs text-muted underline underline-offset-2"
            onClick={() => setParams({})}
          >
            {t("topup.dismiss")}
          </button>
        </div>
      ) : null}
      <Banner tone="info">{t("topup.paymentRequired")}</Banner>
      <Tabs defaultValue={returned ? "legacy" : "checkout"}>
        <TabsList variant="pill" className="w-full flex-nowrap overflow-x-auto sm:w-fit sm:flex-wrap">
          <TabsTrigger value="checkout" className="flex-none gap-1.5">
            <CreditCard className="h-3.5 w-3.5" aria-hidden />
            {t("topup.unified.tabCheckout")}
          </TabsTrigger>
          <TabsTrigger value="crypto" className="flex-none gap-1.5">
            <Coins className="h-3.5 w-3.5" aria-hidden />
            {t("topup.unified.tabCrypto")}
          </TabsTrigger>
          <TabsTrigger value="redeem" className="flex-none gap-1.5">
            <Ticket className="h-3.5 w-3.5" aria-hidden />
            {t("topup.redeemCode")}
          </TabsTrigger>
          <TabsTrigger value="legacy" className="flex-none gap-1.5">
            <ShieldCheck className="h-3.5 w-3.5" aria-hidden />
            {t("topup.unified.tabDirect")}
          </TabsTrigger>
        </TabsList>

        <TabsContent value="checkout" className="mt-4">
          <Card title={t("topup.unified.checkoutTitle")}>
            <UnifiedCheckoutRail />
          </Card>
        </TabsContent>

        <TabsContent value="crypto" className="mt-4">
          <Card
            title={t("topup.unified.cryptoTitle")}
            actions={
              <div className="inline-flex rounded-lg border border-line bg-canvas p-0.5">
                <button
                  type="button"
                  aria-pressed={cryptoTab === "evm"}
                  onClick={() => setCryptoTab("evm")}
                  className={cn(
                    "min-h-8 rounded-md px-3 py-1 text-xs font-medium transition-colors",
                    cryptoTab === "evm" ? "bg-surface text-ink shadow-xs" : "text-muted hover:text-ink",
                  )}
                >
                  {t("topup.unified.cryptoEvm")}
                </button>
                <button
                  type="button"
                  aria-pressed={cryptoTab === "solana"}
                  onClick={() => setCryptoTab("solana")}
                  className={cn(
                    "min-h-8 rounded-md px-3 py-1 text-xs font-medium transition-colors",
                    cryptoTab === "solana" ? "bg-surface text-ink shadow-xs" : "text-muted hover:text-ink",
                  )}
                >
                  {t("topup.solana")}
                </button>
              </div>
            }
          >
            {cryptoTab === "evm" ? <EvmDirectPay /> : <SolanaRail />}
          </Card>
        </TabsContent>

        <TabsContent value="redeem" className="mt-4">
          <Card title={t("topup.redeemACode")}>
            <RedeemRail />
          </Card>
        </TabsContent>

        <TabsContent value="legacy" className="mt-4">
          <div className="grid grid-cols-1 gap-4 lg:grid-cols-3">
            <Card title={t("topup.stripeCheckout")}>
              <StripeRail />
            </Card>
            <Card title={t("topup.airwallexPage")}>
              <AirwallexRail />
            </Card>
            <Card title={t("topup.hyperswitchCheckout")}>
              <HyperswitchRail />
            </Card>
          </div>
        </TabsContent>
      </Tabs>
    </div>
  );
}
