import { useMemo, useState, type FormEvent } from "react";
import { useTranslation } from "react-i18next";
import { ChevronDown, ChevronUp, RefreshCw, Search, Sparkles } from "lucide-react";
import {
  useBulkDeriveSaleBook,
  useFetchPricingPresetsPreview,
  usePricingPresets,
  type MarkupRoundingMode,
  type SaleBook,
  type SaleBulkDeriveResult,
} from "../../api/hooks";
import {
  Badge,
  Banner,
  Button,
  Card,
  Checkbox,
  Field,
  NativeSelect,
  NumberInput,
  Skeleton,
  TableShell,
  Td,
  TextInput,
  credits,
} from "../../components/ui";
import { cn } from "../../lib/utils";

const MARKUP_PRESETS = [
  { label: "1.0x", ratio: "1.0", bps: 10_000 },
  { label: "1.1x", ratio: "1.1", bps: 11_000 },
  { label: "1.2x", ratio: "1.2", bps: 12_000 },
  { label: "1.5x", ratio: "1.5", bps: 15_000 },
  { label: "2.0x", ratio: "2.0", bps: 20_000 },
] as const;

function parseMarkupBps(ratioText: string): number | null {
  const cleaned = ratioText.trim();
  if (!/^\d+(?:\.\d{1,4})?$/.test(cleaned)) return null;
  const [whole, frac = ""] = cleaned.split(".");
  const bps = Number(whole) * 10_000 + Number(frac.padEnd(4, "0"));
  if (!Number.isSafeInteger(bps) || bps < 100 || bps > 1_000_000) return null;
  return bps;
}

function formatMillionRate(minor: number | undefined | null): string {
  if (minor == null) return "—";
  return `$${credits(minor)}`;
}

function PresetsCatalogPanel() {
  const { t } = useTranslation();
  const [open, setOpen] = useState(false);
  const [providerFilter, setProviderFilter] = useState("");
  const [query, setQuery] = useState("");

  const presets = usePricingPresets(undefined, open);
  const feedCheck = useFetchPricingPresetsPreview();

  const providers = useMemo(() => {
    const set = new Set<string>();
    for (const p of presets.data ?? []) set.add(p.provider);
    return [...set].sort();
  }, [presets.data]);

  const filtered = useMemo(() => {
    const needle = query.trim().toLowerCase();
    return (presets.data ?? []).filter((p) => {
      if (providerFilter && p.provider !== providerFilter) return false;
      if (needle && !p.model.toLowerCase().includes(needle)) return false;
      return true;
    });
  }, [presets.data, providerFilter, query]);

  return (
    <div className="rounded-lg border border-line bg-canvas/40 p-3.5">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <button
          type="button"
          aria-expanded={open}
          onClick={() => setOpen((v) => !v)}
          className="flex min-h-9 items-center gap-2 text-sm font-medium text-ink"
        >
          <Sparkles className="h-4 w-4 text-primary" aria-hidden />
          {t("biz.bulkPricing.presetsToggle")}
          {open ? <ChevronUp className="h-4 w-4" /> : <ChevronDown className="h-4 w-4" />}
        </button>
        {open ? (
          <Button
            type="button"
            tone="ghost"
            className="min-h-8 px-2.5 py-1 text-xs"
            isLoading={feedCheck.isPending}
            onClick={() => feedCheck.mutate()}
          >
            <RefreshCw className="h-3.5 w-3.5" />
            {t("biz.bulkPricing.checkFeed")}
          </Button>
        ) : null}
      </div>

      {open ? (
        <div className="mt-3 flex flex-col gap-3 border-t border-line pt-3">
          {feedCheck.error ? (
            <Banner tone="info">
              {feedCheck.error instanceof Error
                ? feedCheck.error.message
                : t("biz.bulkPricing.feedUnavailable")}
            </Banner>
          ) : null}
          {feedCheck.data ? (
            <Banner tone="success">
              {t("biz.bulkPricing.feedResult", {
                total: feedCheck.data.totalPresets,
                diffs: feedCheck.data.diffs.length,
                unchanged: feedCheck.data.unchangedCount,
              })}
            </Banner>
          ) : null}

          <div className="grid grid-cols-1 gap-2.5 sm:grid-cols-2">
            <TextInput
              type="search"
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              placeholder={t("biz.bulkPricing.presetSearch")}
              trailingSlot={<Search className="h-4 w-4" aria-hidden />}
            />
            <NativeSelect
              value={providerFilter}
              onChange={(e) => setProviderFilter(e.target.value)}
            >
              <option value="">{t("biz.bulkPricing.allProviders")}</option>
              {providers.map((p) => (
                <option key={p} value={p}>
                  {p}
                </option>
              ))}
            </NativeSelect>
          </div>

          {presets.isLoading ? (
            <Skeleton className="h-32 w-full" />
          ) : (
            <TableShell
              density="compact"
              sticky={false}
              head={[
                t("biz.bulkPricing.colProvider"),
                t("common.model"),
                t("sale.mode"),
                { label: t("biz.bulkPricing.colInPerM"), align: "right" },
                { label: t("biz.bulkPricing.colOutPerM"), align: "right" },
              ]}
            >
              {filtered.slice(0, 40).map((p) => (
                <tr key={`${p.provider}-${p.model}`}>
                  <td>
                    <Badge tone="secondary">{p.provider}</Badge>
                  </td>
                  <Td mono truncate>
                    {p.model}
                  </Td>
                  <td>{p.billingMode}</td>
                  <Td mono align="right">
                    {formatMillionRate(p.price.inputPricePerMillion)}
                  </Td>
                  <Td mono align="right">
                    {formatMillionRate(p.price.outputPricePerMillion)}
                  </Td>
                </tr>
              ))}
            </TableShell>
          )}
        </div>
      ) : null}
    </div>
  );
}

/**
 * New-API-style Quick Markup & Official Presets Panel (`#business/prices`).
 * Supports dry-run preview (`Supplier -> Derived Sale -> Est. Margin`) and
 * atomic apply + publish + default schedule assignment.
 */
export function SaleBulkDerive({
  books,
  onApplied,
}: {
  books: SaleBook[];
  onApplied: (bookId: string) => void;
}) {
  const { t } = useTranslation();
  const derive = useBulkDeriveSaleBook();

  const [source, setSource] = useState<"channelSupplierPrices" | "officialPresets">(
    "channelSupplierPrices",
  );
  const [ratio, setRatio] = useState("1.2");
  const [roundingMode, setRoundingMode] = useState<MarkupRoundingMode>("ceil");
  const [discountPercent, setDiscountPercent] = useState("0");
  const [targetBookId, setTargetBookId] = useState("");
  const [createDefaultBook, setCreateDefaultBook] = useState(() => books.length === 0);
  const [mergeExisting, setMergeExisting] = useState(true);
  const [autoPublish, setAutoPublish] = useState(true);
  const [scheduleAsDefault, setScheduleAsDefault] = useState(true);
  const [modelsFilter, setModelsFilter] = useState("");
  const [reason, setReason] = useState("");
  const [preview, setPreview] = useState<SaleBulkDeriveResult | null>(null);
  const [appliedResult, setAppliedResult] = useState<SaleBulkDeriveResult | null>(null);
  const [validationError, setValidationError] = useState<string | null>(null);
  const [applyKey, setApplyKey] = useState(() => crypto.randomUUID());

  const markupBps = parseMarkupBps(ratio);
  const parsedDiscount = /^\d+$/.test(discountPercent.trim())
    ? Number(discountPercent.trim())
    : -1;
  const discountValid = parsedDiscount >= 0 && parsedDiscount <= 99;

  function clearIntent() {
    setApplyKey(crypto.randomUUID());
    setValidationError(null);
    setAppliedResult(null);
  }

  function buildPayload(dryRun: boolean) {
    if (markupBps == null) {
      setValidationError(t("biz.bulkPricing.invalidRatio"));
      return null;
    }
    if (!discountValid) {
      setValidationError(t("biz.bulkPricing.invalidDiscount"));
      return null;
    }
    if (!dryRun && !targetBookId && !createDefaultBook) {
      setValidationError(t("biz.bulkPricing.chooseTarget"));
      return null;
    }
    const models = modelsFilter
      .split(",")
      .map((s) => s.trim())
      .filter(Boolean);

    return {
      idempotencyKey: dryRun ? null : applyKey,
      reason: dryRun ? null : reason.trim() || null,
      source,
      channelIds: null,
      models: models.length > 0 ? models : null,
      markupBps,
      roundingMode,
      discountPercent: parsedDiscount,
      targetBookId: targetBookId || null,
      createDefaultBook,
      mergeExisting,
      autoPublish,
      scheduleAsDefault: autoPublish ? scheduleAsDefault : false,
      dryRun,
    };
  }

  async function handlePreview() {
    setValidationError(null);
    setAppliedResult(null);
    const payload = buildPayload(true);
    if (!payload) return;
    try {
      const res = await derive.mutateAsync(payload);
      setPreview(res);
    } catch {
      // handled by derive.error
    }
  }

  async function handleApply(e: FormEvent) {
    e.preventDefault();
    setValidationError(null);
    if (!reason.trim()) {
      setValidationError(t("biz.bulkPricing.reasonRequired"));
      return;
    }
    const payload = buildPayload(false);
    if (!payload) return;
    try {
      const res = await derive.mutateAsync(payload);
      setAppliedResult(res);
      setPreview(res);
      setApplyKey(crypto.randomUUID());
      setReason("");
      if (res.bookId) onApplied(res.bookId);
    } catch {
      // keep applyKey for safe idempotent retry
    }
  }

  return (
    <Card title={t("biz.bulkPricing.title")}>
      <div className="flex flex-col gap-4">
        <p className="text-sm text-muted">{t("biz.bulkPricing.intro")}</p>

        <form onSubmit={(e) => void handleApply(e)} className="flex flex-col gap-4">
          <div className="grid grid-cols-1 gap-3.5 md:grid-cols-2 xl:grid-cols-4">
            <Field label={t("biz.bulkPricing.sourceLabel")}>
              <NativeSelect
                value={source}
                onChange={(e) => {
                  clearIntent();
                  setSource(e.target.value as typeof source);
                }}
              >
                <option value="channelSupplierPrices">
                  {t("biz.bulkPricing.sourceChannels")}
                </option>
                <option value="officialPresets">
                  {t("biz.bulkPricing.sourcePresets")}
                </option>
              </NativeSelect>
            </Field>

            <Field
              label={t("biz.bulkPricing.multiplierLabel")}
              hint={
                markupBps != null
                  ? t("biz.bulkPricing.bpsHint", { bps: markupBps })
                  : t("biz.bulkPricing.invalidRatio")
              }
            >
              <div className="flex flex-col gap-1.5">
                <NumberInput
                  min={0.01}
                  max={100}
                  step="0.0001"
                  value={ratio}
                  onChange={(e) => {
                    clearIntent();
                    setRatio(e.target.value);
                  }}
                />
                <div className="flex flex-wrap gap-1">
                  {MARKUP_PRESETS.map((preset) => (
                    <button
                      key={preset.label}
                      type="button"
                      onClick={() => {
                        clearIntent();
                        setRatio(preset.ratio);
                      }}
                      className={cn(
                        "rounded-md border px-2 py-0.5 text-xs font-medium transition-colors",
                        markupBps === preset.bps
                          ? "border-primary bg-primary-soft text-primary"
                          : "border-line bg-surface text-muted hover:text-ink",
                      )}
                    >
                      {preset.label}
                    </button>
                  ))}
                </div>
              </div>
            </Field>

            <Field label={t("biz.bulkPricing.roundingLabel")}>
              <NativeSelect
                value={roundingMode}
                onChange={(e) => {
                  clearIntent();
                  setRoundingMode(e.target.value as MarkupRoundingMode);
                }}
              >
                <option value="ceil">{t("biz.bulkPricing.rounding.ceil")}</option>
                <option value="halfUp">{t("biz.bulkPricing.rounding.halfUp")}</option>
                <option value="floor">{t("biz.bulkPricing.rounding.floor")}</option>
              </NativeSelect>
            </Field>

            <Field label={t("biz.bulkPricing.discountLabel")}>
              <NumberInput
                min={0}
                max={99}
                step={1}
                value={discountPercent}
                onChange={(e) => {
                  clearIntent();
                  setDiscountPercent(e.target.value);
                }}
              />
            </Field>
          </div>

          <div className="grid grid-cols-1 gap-3.5 md:grid-cols-2">
            <Field label={t("biz.bulkPricing.targetBookLabel")}>
              <NativeSelect
                value={targetBookId}
                onChange={(e) => {
                  clearIntent();
                  setTargetBookId(e.target.value);
                }}
              >
                <option value="">{t("biz.bulkPricing.noBookSelected")}</option>
                {books.map((b) => (
                  <option key={b.id} value={b.id}>
                    {b.name}
                  </option>
                ))}
              </NativeSelect>
            </Field>

            <Field
              label={t("biz.bulkPricing.modelsFilterLabel")}
              hint={t("biz.bulkPricing.modelsFilterHint")}
            >
              <TextInput
                value={modelsFilter}
                placeholder="gpt-4o, claude-sonnet-4-5"
                onChange={(e) => {
                  clearIntent();
                  setModelsFilter(e.target.value);
                }}
              />
            </Field>
          </div>

          <div className="flex flex-wrap gap-x-6 gap-y-2 rounded-lg border border-line bg-canvas/40 px-3.5 py-2.5 text-xs">
            <label className="inline-flex min-h-8 cursor-pointer items-center gap-2">
              <Checkbox
                checked={createDefaultBook}
                onCheckedChange={(v) => {
                  clearIntent();
                  setCreateDefaultBook(v === true);
                }}
              />
              <span>{t("biz.bulkPricing.optCreateDefault")}</span>
            </label>
            <label className="inline-flex min-h-8 cursor-pointer items-center gap-2">
              <Checkbox
                checked={mergeExisting}
                onCheckedChange={(v) => {
                  clearIntent();
                  setMergeExisting(v === true);
                }}
              />
              <span>{t("biz.bulkPricing.optMergeExisting")}</span>
            </label>
            <label className="inline-flex min-h-8 cursor-pointer items-center gap-2">
              <Checkbox
                checked={autoPublish}
                onCheckedChange={(v) => {
                  clearIntent();
                  setAutoPublish(v === true);
                }}
              />
              <span>{t("biz.bulkPricing.optAutoPublish")}</span>
            </label>
            <label className="inline-flex min-h-8 cursor-pointer items-center gap-2">
              <Checkbox
                checked={autoPublish && scheduleAsDefault}
                disabled={!autoPublish}
                onCheckedChange={(v) => {
                  clearIntent();
                  setScheduleAsDefault(v === true);
                }}
              />
              <span className={!autoPublish ? "text-muted" : undefined}>
                {t("biz.bulkPricing.optScheduleDefault")}
              </span>
            </label>
          </div>

          <Field label={t("sale.reason")}>
            <TextInput
              value={reason}
              maxLength={500}
              placeholder={t("biz.bulkPricing.reasonPlaceholder")}
              onChange={(e) => setReason(e.target.value)}
            />
          </Field>

          {validationError ? <Banner tone="error">{validationError}</Banner> : null}
          {derive.error ? (
            <Banner tone="error">
              {derive.error instanceof Error ? derive.error.message : t("biz.loadError")}
            </Banner>
          ) : null}
          {appliedResult ? (
            <Banner tone="success">
              {t("biz.bulkPricing.appliedSummary", {
                count: appliedResult.rows.length,
                revision: appliedResult.draftRevision ?? "—",
                version: appliedResult.publishedVersion ?? "—",
              })}
            </Banner>
          ) : null}

          <div className="flex flex-wrap items-center gap-2.5">
            <Button
              type="button"
              tone="ghost"
              isLoading={derive.isPending}
              onClick={() => void handlePreview()}
            >
              {t("biz.bulkPricing.previewButton")}
            </Button>
            <Button
              type="submit"
              isLoading={derive.isPending}
              disabled={!reason.trim() || (!targetBookId && !createDefaultBook)}
            >
              {t("biz.bulkPricing.applyButton")}
            </Button>
          </div>
        </form>

        {/* Dry-run / applied preview table */}
        {preview ? (
          <div className="flex flex-col gap-2">
            <div className="flex items-center justify-between gap-2 text-xs text-muted">
              <span>
                {preview.applied
                  ? t("biz.bulkPricing.appliedPreviewTitle", { count: preview.rows.length })
                  : t("biz.bulkPricing.dryRunPreviewTitle", { count: preview.rows.length })}
              </span>
            </div>
            <TableShell
              density="compact"
              sticky={false}
              head={[
                t("common.model"),
                t("sale.mode"),
                { label: t("biz.bulkPricing.colSupplierIn"), align: "right" },
                { label: t("biz.bulkPricing.colSaleIn"), align: "right" },
                { label: t("biz.bulkPricing.colSupplierOut"), align: "right" },
                { label: t("biz.bulkPricing.colSaleOut"), align: "right" },
                { label: t("biz.bulkPricing.colEstMargin"), align: "right" },
              ]}
            >
              {preview.rows.map((row) => (
                <tr key={row.model}>
                  <Td mono truncate>
                    {row.model}
                  </Td>
                  <td>{row.billingMode}</td>
                  <Td mono align="right">
                    {formatMillionRate(row.supplierPrice.inputPricePerMillion)}
                  </Td>
                  <Td mono align="right">
                    {formatMillionRate(row.derivedSaleTerms.price.inputPricePerMillion)}
                  </Td>
                  <Td mono align="right">
                    {formatMillionRate(row.supplierPrice.outputPricePerMillion)}
                  </Td>
                  <Td mono align="right">
                    {formatMillionRate(row.derivedSaleTerms.price.outputPricePerMillion)}
                  </Td>
                  <Td mono align="right">
                    {row.estimatedMarginBps != null ? (
                      <Badge tone={row.estimatedMarginBps < 0 ? "danger" : "success"}>
                        {(row.estimatedMarginBps / 100).toFixed(1)}%
                      </Badge>
                    ) : (
                      "—"
                    )}
                  </Td>
                </tr>
              ))}
            </TableShell>
          </div>
        ) : null}

        <PresetsCatalogPanel />
      </div>
    </Card>
  );
}
