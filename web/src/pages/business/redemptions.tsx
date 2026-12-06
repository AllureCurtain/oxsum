import { useState, type FormEvent } from "react";
import { useTranslation } from "react-i18next";
import { Check, Copy, Download, Ticket } from "lucide-react";
import {
  useBusiness,
  useBusinessRedemptions,
  useCapability,
  useDisplay,
  useMintBusinessRedemptions,
  type BusinessMintRedemptionResult,
} from "../../api/hooks";
import {
  Badge,
  Banner,
  Button,
  Card,
  Cr,
  EmptyRows,
  Field,
  NativeSelect,
  NumberInput,
  Skeleton,
  TableShell,
  Td,
  TextInput,
  copyToClipboard,
  credits,
} from "../../components/ui";
import { decimalMinor } from "../../lib/money";

function escapeCsvCell(value: string): string {
  const safe = /^[=+\-@\t\r]/.test(value) ? `'${value}` : value;
  return `"${safe.replace(/"/g, '""')}"`;
}

function downloadCodesCsv(result: BusinessMintRedemptionResult) {
  const header = ["code", "batchId", "label", "creditAmount", "expiresAt"].join(",");
  const cr = credits(result.amountMinor);
  const rows = result.codes.map((code) =>
    [
      escapeCsvCell(code),
      escapeCsvCell(result.batchId),
      escapeCsvCell(result.label ?? ""),
      escapeCsvCell(cr),
      escapeCsvCell(result.expiresAt ?? ""),
    ].join(","),
  );
  const blob = new Blob([[header, ...rows].join("\n")], { type: "text/csv;charset=utf-8;" });
  const url = URL.createObjectURL(blob);
  const link = document.createElement("a");
  link.href = url;
  link.download = `oxsum-redemptions-${result.batchId.slice(0, 8)}.csv`;
  document.body.appendChild(link);
  link.click();
  document.body.removeChild(link);
  URL.revokeObjectURL(url);
}

/**
 * Staff batch redemption code manager (`#business/redemptions`):
 * mint plaintext `oxr-` batches once with copy-all / CSV export, inspect batch
 * redemption progress, and filter redacted code rows.
 */
export function BusinessRedemptions() {
  const { t } = useTranslation();
  const business = useBusiness();
  const canMint = useCapability(business.data, "fundsWrite");
  const display = useDisplay();

  const [statusFilter, setStatusFilter] = useState<"" | "active" | "redeemed" | "expired">("");
  const list = useBusinessRedemptions(
    statusFilter ? { status: statusFilter } : undefined,
  );
  const mint = useMintBusinessRedemptions();

  const [count, setCount] = useState("10");
  const [amount, setAmount] = useState("10");
  const [label, setLabel] = useState("");
  const [expiresAt, setExpiresAt] = useState("");
  const [reason, setReason] = useState("");
  const [intentKey, setIntentKey] = useState(() => crypto.randomUUID());
  const [minted, setMinted] = useState<BusinessMintRedemptionResult | null>(null);
  const [validation, setValidation] = useState<string | null>(null);
  const [copiedAll, setCopiedAll] = useState(false);

  async function handleMint(e: FormEvent) {
    e.preventDefault();
    setValidation(null);
    const n = /^\d+$/.test(count.trim()) ? Number(count.trim()) : 0;
    const minor = decimalMinor(amount, 6);
    if (n < 1 || n > 500) {
      setValidation(t("biz.redemptions.invalidCount"));
      return;
    }
    if (minor == null || minor <= 0) {
      setValidation(t("biz.redemptions.invalidAmount"));
      return;
    }
    if (!reason.trim()) {
      setValidation(t("biz.redemptions.reasonRequired"));
      return;
    }
    try {
      const res = await mint.mutateAsync({
        idempotencyKey: intentKey,
        reason: reason.trim(),
        count: n,
        amountMinor: minor,
        expiresAt: expiresAt ? new Date(expiresAt).toISOString() : null,
        label: label.trim() || null,
      });
      setMinted(res);
      setIntentKey(crypto.randomUUID());
      setReason("");
      setLabel("");
    } catch {
      // keep intentKey so retry replays safely
    }
  }

  return (
    <div className="flex flex-col gap-6">
      <div>
        <h2 className="text-xl font-bold">{t("biz.redemptions.title")}</h2>
        <p className="mt-0.5 text-sm text-muted">{t("biz.redemptions.intro")}</p>
      </div>

      {canMint ? (
        <Card title={t("biz.redemptions.mintTitle")}>
          <form onSubmit={(e) => void handleMint(e)} className="flex flex-col gap-4">
            <div className="grid grid-cols-1 gap-3.5 sm:grid-cols-2 lg:grid-cols-4">
              <Field label={t("biz.redemptions.count")}>
                <NumberInput
                  min={1}
                  max={500}
                  step={1}
                  required
                  value={count}
                  onChange={(e) => {
                    setIntentKey(crypto.randomUUID());
                    setCount(e.target.value);
                  }}
                />
              </Field>
              <Field label={t("biz.redemptions.amount")} hint={t("biz.redemptions.amountHint")}>
                <TextInput
                  inputMode="decimal"
                  required
                  value={amount}
                  onChange={(e) => {
                    setIntentKey(crypto.randomUUID());
                    setAmount(e.target.value);
                  }}
                />
              </Field>
              <Field label={t("biz.redemptions.label")}>
                <TextInput
                  maxLength={120}
                  value={label}
                  placeholder="partner-q4"
                  onChange={(e) => {
                    setIntentKey(crypto.randomUUID());
                    setLabel(e.target.value);
                  }}
                />
              </Field>
              <Field label={t("biz.redemptions.expiresAt")}>
                <TextInput
                  type="datetime-local"
                  value={expiresAt}
                  onChange={(e) => {
                    setIntentKey(crypto.randomUUID());
                    setExpiresAt(e.target.value);
                  }}
                />
              </Field>
            </div>

            <Field label={t("biz.reason")}>
              <TextInput
                required
                maxLength={500}
                value={reason}
                placeholder={t("biz.redemptions.reasonPlaceholder")}
                onChange={(e) => setReason(e.target.value)}
              />
            </Field>

            {validation ? <Banner tone="error">{validation}</Banner> : null}
            {mint.error ? (
              <Banner tone="error">
                {mint.error instanceof Error ? mint.error.message : t("biz.loadError")}
              </Banner>
            ) : null}

            <div>
              <Button type="submit" isLoading={mint.isPending} disabled={!reason.trim()}>
                {t("biz.redemptions.mintButton")}
              </Button>
            </div>
          </form>
        </Card>
      ) : null}

      {minted ? (
        <Card
          title={t("biz.redemptions.mintedTitle", { count: minted.codes.length })}
          actions={
            <div className="flex flex-wrap gap-2">
              <Button
                type="button"
                tone="ghost"
                className="min-h-8 px-2.5 py-1 text-xs"
                onClick={async () => {
                  if (await copyToClipboard(minted.codes.join("\n"))) {
                    setCopiedAll(true);
                    setTimeout(() => setCopiedAll(false), 1800);
                  }
                }}
              >
                {copiedAll ? <Check className="h-3.5 w-3.5 text-success" /> : <Copy className="h-3.5 w-3.5" />}
                {copiedAll ? t("common.copied") : t("biz.redemptions.copyAll")}
              </Button>
              <Button
                type="button"
                tone="ghost"
                className="min-h-8 px-2.5 py-1 text-xs"
                onClick={() => downloadCodesCsv(minted)}
              >
                <Download className="h-3.5 w-3.5" />
                {t("biz.redemptions.exportCsv")}
              </Button>
            </div>
          }
        >
          <Banner tone="warn" className="mb-3">
            {t("biz.redemptions.onceWarning")}
          </Banner>
          <pre className="mono max-h-60 overflow-auto rounded-lg border border-line bg-canvas p-3 text-xs leading-relaxed text-ink">
            {minted.codes.join("\n")}
          </pre>
        </Card>
      ) : null}

      <Card title={t("biz.redemptions.batchesTitle")}>
        {list.isError ? (
          <Banner tone="error">{t("biz.loadError")}</Banner>
        ) : list.isLoading ? (
          <Skeleton className="h-28 w-full" />
        ) : (
          <TableShell
            density="compact"
            sticky={false}
            head={[
              t("biz.redemptions.colLabel"),
              { label: t("common.amount"), align: "right" },
              { label: t("biz.redemptions.colCount"), align: "right" },
              { label: t("biz.redemptions.colActive"), align: "right" },
              { label: t("biz.redemptions.colRedeemed"), align: "right" },
              { label: t("biz.redemptions.colExpired"), align: "right" },
              t("biz.redemptions.colCreated"),
            ]}
          >
            {(list.data?.batches ?? []).map((b) => (
              <tr key={b.batchId}>
                <td>{b.label ?? <span className="mono text-xs text-muted">{b.batchId.slice(0, 8)}</span>}</td>
                <Td mono align="right"><Cr minor={b.amountMinor} currency={display} /></Td>
                <Td mono align="right">{b.count}</Td>
                <Td mono align="right">{b.activeCount}</Td>
                <Td mono align="right">{b.redeemedCount}</Td>
                <Td mono align="right">{b.expiredCount}</Td>
                <Td>{b.createdAt.slice(0, 10)}</Td>
              </tr>
            ))}
            {(list.data?.batches.length ?? 0) === 0 ? (
              <EmptyRows colSpan={7} icon={<Ticket />}>
                {t("biz.redemptions.empty")}
              </EmptyRows>
            ) : null}
          </TableShell>
        )}
      </Card>

      <Card
        title={t("biz.redemptions.codesTitle")}
        actions={
          <NativeSelect
            aria-label={t("common.status")}
            value={statusFilter}
            onChange={(e) => setStatusFilter(e.target.value as typeof statusFilter)}
            className="h-9 text-xs"
          >
            <option value="">{t("common.all")}</option>
            <option value="active">{t("biz.redemptions.status.active")}</option>
            <option value="redeemed">{t("biz.redemptions.status.redeemed")}</option>
            <option value="expired">{t("biz.redemptions.status.expired")}</option>
          </NativeSelect>
        }
      >
        <TableShell
          density="compact"
          sticky={false}
          loading={list.isLoading ? 4 : 0}
          head={[
            t("biz.redemptions.colCodeId"),
            t("common.status"),
            { label: t("common.amount"), align: "right" },
            t("biz.redemptions.colRedeemedAt"),
            t("biz.redemptions.colCreated"),
          ]}
        >
          {!list.isLoading &&
            (list.data?.codes ?? []).map((c) => (
              <tr key={c.codeId}>
                <Td mono truncate>{c.codeId}</Td>
                <td>
                  <Badge
                    tone={
                      c.status === "active"
                        ? "success"
                        : c.status === "redeemed"
                          ? "default"
                          : "secondary"
                    }
                  >
                    {t(`biz.redemptions.status.${c.status}`)}
                  </Badge>
                </td>
                <Td mono align="right"><Cr minor={c.amountMinor} currency={display} /></Td>
                <Td>{c.redeemedAt ? c.redeemedAt.slice(0, 16).replace("T", " ") : "—"}</Td>
                <Td>{c.createdAt.slice(0, 16).replace("T", " ")}</Td>
              </tr>
            ))}
          {!list.isLoading && (list.data?.codes.length ?? 0) === 0 ? (
            <EmptyRows colSpan={5} icon={<Ticket />}>
              {t("biz.redemptions.emptyCodes")}
            </EmptyRows>
          ) : null}
        </TableShell>
      </Card>
    </div>
  );
}
