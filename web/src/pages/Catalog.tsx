import { useEffect, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router-dom";
import {
  ArrowRight,
  ExternalLink,
  RotateCcw,
  Search,
  ShieldCheck,
  Sparkles,
  Tags,
  X,
} from "lucide-react";
import {
  usePublicPricing,
  type PublicPricingCatalog,
  type PublicPricingModel,
} from "../api/hooks";
import { LanguageSwitcher } from "../components/LanguageSwitcher";
import {
  Badge,
  Card,
  CopyButton,
  EmptyRows,
  PageState,
  Skeleton,
  SURFACE,
  TableShell,
  Td,
  TextInput,
  credits,
} from "../components/ui";
import { applyBranding } from "../lib/branding";
import { cn } from "../lib/utils";

const MODE_ORDER = ["chat", "embeddings", "rerank", "event"] as const;

function formatPublicPrice(minor: number | null | undefined, currency: string): string {
  if (minor == null) return "—";
  const formatted = credits(minor);
  return currency === "USD" ? `$${formatted}` : `${formatted} ${currency}`;
}

function outputPriceFor(model: PublicPricingModel): number | undefined {
  const { billingMode, salePrice } = model;
  if ((billingMode === "embeddings" || billingMode === "rerank") && !salePrice.outputPricePerMillion) {
    return undefined;
  }
  return salePrice.outputPricePerMillion;
}

export function CatalogView({ catalog }: { catalog: PublicPricingCatalog }) {
  const { t } = useTranslation();
  const [query, setQuery] = useState("");
  const [selectedMode, setSelectedMode] = useState<string>("all");
  const [selectedModality, setSelectedModality] = useState<string>("all");

  useEffect(() => {
    applyBranding({
      ...catalog.business,
      contactEmail: null,
      publicCatalogEnabled: true,
    });
  }, [catalog.business]);

  const gatewayBaseUrl =
    typeof window !== "undefined" ? `${window.location.origin}/v1` : "/v1";

  const modeCounts = useMemo(() => {
    const counts = new Map<string, number>();
    for (const m of catalog.models) {
      counts.set(m.billingMode, (counts.get(m.billingMode) ?? 0) + 1);
    }
    return counts;
  }, [catalog.models]);

  const availableModes = useMemo(
    () => MODE_ORDER.filter((mode) => (modeCounts.get(mode) ?? 0) > 0),
    [modeCounts],
  );

  const availableModalities = useMemo(() => {
    const set = new Set<string>();
    for (const m of catalog.models) {
      for (const mod of m.modalities) set.add(mod);
    }
    return [...set].sort();
  }, [catalog.models]);

  const hasPerRequestPricing = useMemo(
    () => catalog.models.some((m) => m.salePrice.costPerRequest != null),
    [catalog.models],
  );

  const filteredModels = useMemo(() => {
    const needle = query.trim().toLowerCase();
    return catalog.models.filter((m) => {
      if (selectedMode !== "all" && m.billingMode !== selectedMode) return false;
      if (selectedModality !== "all" && !m.modalities.includes(selectedModality)) return false;
      if (needle && !m.model.toLowerCase().includes(needle)) return false;
      return true;
    });
  }, [catalog.models, query, selectedMode, selectedModality]);

  const hasActiveFilters =
    query.trim() !== "" || selectedMode !== "all" || selectedModality !== "all";

  function resetFilters() {
    setQuery("");
    setSelectedMode("all");
    setSelectedModality("all");
  }

  const businessName = catalog.business.name || "oxsum";

  return (
    <div className="min-h-screen overflow-x-clip bg-canvas text-ink">
      {/* Sticky public topbar */}
      <header className="sticky top-0 z-30 border-b border-line bg-surface/95 backdrop-blur">
        <div className="mx-auto flex h-[var(--topbar-h)] max-w-6xl items-center justify-between gap-3 px-4 sm:px-6">
          <div className="flex min-w-0 items-center gap-2.5">
            {catalog.business.logoUrl ? (
              <img
                src={catalog.business.logoUrl}
                alt={businessName}
                className="h-7 w-auto max-w-36 object-contain"
              />
            ) : (
              <span className="truncate text-lg font-bold tracking-tight text-ink">
                {businessName}
              </span>
            )}
            <Badge tone="secondary" className="hidden sm:inline-flex">
              {t("catalog.badge")}
            </Badge>
          </div>
          <div className="flex shrink-0 items-center gap-2 sm:gap-3">
            <LanguageSwitcher />
            <Link
              to="/login"
              className="inline-flex min-h-9 items-center rounded-lg border border-line bg-surface px-3 py-1.5 text-sm font-medium text-ink transition-colors hover:bg-canvas"
            >
              {t("catalog.signIn")}
            </Link>
            <Link
              to="/register"
              className="inline-flex min-h-9 items-center gap-1.5 rounded-lg bg-primary px-3.5 py-1.5 text-sm font-medium text-white shadow-[0_2px_8px_rgba(45,91,216,.28)] transition-colors hover:bg-primary-hover"
            >
              {t("catalog.getStarted")}
              <ArrowRight className="h-3.5 w-3.5" aria-hidden />
            </Link>
          </div>
        </div>
      </header>

      <main className="mx-auto flex max-w-6xl flex-col gap-6 px-4 py-6 sm:px-6 sm:py-8">
        {/* Compact Cobalt Trust Hero so pricing directory lands above the fold */}
        <section
          className={cn(
            SURFACE,
            "relative overflow-hidden p-5 sm:p-7",
          )}
        >
          <div
            aria-hidden
            className="pointer-events-none absolute inset-0"
            style={{
              background:
                "radial-gradient(560px 280px at 100% 0%, rgba(45, 91, 216, .08), transparent 70%)",
            }}
          />
          <div className="relative flex flex-col gap-5 lg:flex-row lg:items-center lg:justify-between">
            <div className="max-w-2xl space-y-2.5">
              <div className="inline-flex items-center gap-1.5 rounded-full border border-line bg-canvas px-2.5 py-1 text-xs font-medium text-muted">
                <Sparkles className="h-3.5 w-3.5 text-primary" aria-hidden />
                {t("catalog.eyebrow")}
              </div>
              <h1 className="text-2xl font-bold tracking-tight text-ink sm:text-3xl">
                {t("catalog.heroTitle", { name: businessName })}
              </h1>
              <p className="text-sm leading-relaxed text-muted sm:text-[15px]">
                {t("catalog.heroSubtitle")}
              </p>
              <div className="flex flex-wrap items-center gap-2.5 pt-1">
                <Link
                  to="/register"
                  className="inline-flex min-h-10 items-center gap-2 rounded-lg bg-primary px-4 py-2 text-sm font-medium text-white shadow-[0_2px_8px_rgba(45,91,216,.28)] transition-colors hover:bg-primary-hover"
                >
                  {t("catalog.createAccount")}
                  <ArrowRight className="h-4 w-4" aria-hidden />
                </Link>
                <Link
                  to="/login"
                  className="inline-flex min-h-10 items-center rounded-lg border border-line bg-surface px-4 py-2 text-sm font-medium text-ink transition-colors hover:bg-canvas"
                >
                  {t("catalog.signIn")}
                </Link>
                {catalog.business.helpUrl ? (
                  <a
                    href={catalog.business.helpUrl}
                    target="_blank"
                    rel="noreferrer"
                    className="inline-flex min-h-10 items-center gap-1.5 rounded-lg px-3 py-2 text-sm text-muted transition-colors hover:text-ink"
                  >
                    {t("catalog.helpDocs")}
                    <ExternalLink className="h-3.5 w-3.5" aria-hidden />
                  </a>
                ) : null}
              </div>
            </div>

            {/* Summary KPI + endpoint strip */}
            <div className="grid grid-cols-2 gap-3 rounded-lg border border-line bg-canvas p-4 sm:min-w-72">
              <div>
                <p className="text-[11px] font-medium uppercase tracking-wider text-muted">
                  {t("catalog.statModels")}
                </p>
                <p className="tnum mt-1 text-2xl font-bold text-ink">
                  {catalog.models.length}
                </p>
              </div>
              <div>
                <p className="text-[11px] font-medium uppercase tracking-wider text-muted">
                  {t("catalog.statCurrency")}
                </p>
                <p className="tnum mt-1 text-2xl font-bold text-ink">
                  {catalog.currency}
                </p>
              </div>
              <div className="col-span-2 border-t border-line pt-3">
                <p className="text-[11px] font-medium uppercase tracking-wider text-muted">
                  {t("catalog.statEndpoint")}
                </p>
                <div className="mt-1 flex items-center justify-between gap-2 rounded-md border border-line bg-surface px-2.5 py-1.5">
                  <code className="mono truncate text-xs text-ink">{gatewayBaseUrl}</code>
                  <CopyButton value={gatewayBaseUrl} />
                </div>
              </div>
            </div>
          </div>
        </section>

        {/* Interactive Filter Bar */}
        <Card
          title={t("catalog.directoryTitle")}
          actions={
            <span className="tnum text-xs text-muted">
              {t("catalog.showingCount", {
                shown: filteredModels.length,
                total: catalog.models.length,
              })}
            </span>
          }
        >
          <div className="flex flex-col gap-3">
            <div className="flex flex-col gap-3 sm:flex-row sm:items-center sm:justify-between">
              <div className="relative w-full sm:max-w-sm">
                <TextInput
                  type="search"
                  value={query}
                  onChange={(e) => setQuery(e.target.value)}
                  placeholder={t("catalog.searchPlaceholder")}
                  aria-label={t("catalog.searchLabel")}
                  trailingSlot={
                    query ? (
                      <button
                        type="button"
                        onClick={() => setQuery("")}
                        aria-label={t("catalog.clearSearch")}
                        className="inline-flex h-6 w-6 items-center justify-center rounded hover:bg-canvas hover:text-ink"
                      >
                        <X className="h-3.5 w-3.5" />
                      </button>
                    ) : (
                      <Search className="h-4 w-4" aria-hidden />
                    )
                  }
                />
              </div>

              {availableModes.length > 0 ? (
                <div
                  role="group"
                  aria-label={t("catalog.filterMode")}
                  className="flex flex-nowrap items-center gap-1.5 overflow-x-auto pb-1 sm:flex-wrap sm:pb-0"
                >
                  <FilterPill
                    active={selectedMode === "all"}
                    onClick={() => setSelectedMode("all")}
                  >
                    {t("common.all")} ({catalog.models.length})
                  </FilterPill>
                  {availableModes.map((mode) => (
                    <FilterPill
                      key={mode}
                      active={selectedMode === mode}
                      onClick={() => setSelectedMode(mode)}
                    >
                      {mode} ({modeCounts.get(mode) ?? 0})
                    </FilterPill>
                  ))}
                </div>
              ) : null}
            </div>

            {availableModalities.length > 0 ? (
              <div
                role="group"
                aria-label={t("catalog.filterModality")}
                className="flex flex-nowrap items-center gap-1.5 overflow-x-auto pb-1 sm:flex-wrap sm:pb-0"
              >
                <span className="shrink-0 text-xs font-medium text-muted">
                  {t("catalog.modalitiesLabel")}:
                </span>
                <FilterPill
                  active={selectedModality === "all"}
                  onClick={() => setSelectedModality("all")}
                >
                  {t("common.all")}
                </FilterPill>
                {availableModalities.map((mod) => (
                  <FilterPill
                    key={mod}
                    active={selectedModality === mod}
                    onClick={() => setSelectedModality(mod)}
                  >
                    {mod}
                  </FilterPill>
                ))}
              </div>
            ) : null}

            {/* Desktop table */}
            <div className="hidden md:block">
              <TableShell
                head={[
                  t("common.model"),
                  t("catalog.colMode"),
                  t("catalog.colModalities"),
                  { label: t("catalog.colInput"), align: "right" },
                  { label: t("catalog.colOutput"), align: "right" },
                  { label: t("catalog.colCacheRead"), align: "right" },
                  ...(hasPerRequestPricing
                    ? [{ label: t("catalog.colPerRequest"), align: "right" as const }]
                    : []),
                ]}
                sticky={false}
              >
                {filteredModels.map((m) => (
                  <tr key={m.model}>
                    <td className="py-2.5 pr-3">
                      <div className="flex items-center gap-1.5">
                        <code className="mono font-medium text-ink">{m.model}</code>
                        <CopyButton value={m.model} />
                      </div>
                    </td>
                    <td>
                      <Badge variant="secondary">{m.billingMode}</Badge>
                    </td>
                    <td>
                      <div className="flex flex-wrap gap-1">
                        {m.modalities.length > 0 ? (
                          m.modalities.map((mod) => (
                            <Badge key={mod} tone="secondary">
                              {mod}
                            </Badge>
                          ))
                        ) : (
                          <span className="text-muted">—</span>
                        )}
                      </div>
                    </td>
                    <Td mono align="right">
                      {formatPublicPrice(m.salePrice.inputPricePerMillion, catalog.currency)}
                    </Td>
                    <Td mono align="right">
                      {formatPublicPrice(outputPriceFor(m), catalog.currency)}
                    </Td>
                    <Td mono align="right">
                      {formatPublicPrice(m.salePrice.cacheReadPricePerMillion, catalog.currency)}
                    </Td>
                    {hasPerRequestPricing ? (
                      <Td mono align="right">
                        {formatPublicPrice(m.salePrice.costPerRequest, catalog.currency)}
                      </Td>
                    ) : null}
                  </tr>
                ))}

                {filteredModels.length === 0 ? (
                  <EmptyRows colSpan={hasPerRequestPricing ? 7 : 6} icon={<Tags />}>
                    <p>{hasActiveFilters ? t("catalog.noMatches") : t("catalog.empty")}</p>
                    {hasActiveFilters ? (
                      <button
                        type="button"
                        onClick={resetFilters}
                        className="mt-2 inline-flex min-h-9 items-center gap-1.5 rounded-lg border border-line bg-surface px-3 py-1.5 text-xs font-medium text-ink hover:bg-canvas"
                      >
                        <RotateCcw className="h-3.5 w-3.5" aria-hidden />
                        {t("catalog.resetFilters")}
                      </button>
                    ) : null}
                  </EmptyRows>
                ) : null}
              </TableShell>
            </div>

            {/* Mobile stacked cards (390px clean layout, zero horizontal scroll) */}
            <div className="flex flex-col gap-3 md:hidden">
              {filteredModels.length === 0 ? (
                <PageState icon={<Tags className="mx-auto h-7 w-7" strokeWidth={1.5} />}>
                  <p>{hasActiveFilters ? t("catalog.noMatches") : t("catalog.empty")}</p>
                  {hasActiveFilters ? (
                    <button
                      type="button"
                      onClick={resetFilters}
                      className="mt-3 inline-flex min-h-9 items-center gap-1.5 rounded-lg border border-line bg-surface px-3 py-1.5 text-xs font-medium text-ink hover:bg-canvas"
                    >
                      <RotateCcw className="h-3.5 w-3.5" aria-hidden />
                      {t("catalog.resetFilters")}
                    </button>
                  ) : null}
                </PageState>
              ) : (
                filteredModels.map((m) => (
                  <div
                    key={m.model}
                    className="rounded-lg border border-line bg-canvas/50 p-3.5"
                  >
                    <div className="flex items-start justify-between gap-2">
                      <code className="mono break-all text-sm font-semibold text-ink">
                        {m.model}
                      </code>
                      <CopyButton value={m.model} className="shrink-0" />
                    </div>
                    <div className="mt-2 flex flex-wrap gap-1.5">
                      <Badge variant="secondary">{m.billingMode}</Badge>
                      {m.modalities.map((mod) => (
                        <Badge key={mod} tone="secondary">
                          {mod}
                        </Badge>
                      ))}
                    </div>
                    <dl className="mt-3 grid grid-cols-2 gap-x-4 gap-y-2 border-t border-line pt-2.5 text-xs">
                      <div>
                        <dt className="text-muted">{t("catalog.colInput")}</dt>
                        <dd className="mono tnum mt-0.5 font-medium text-ink">
                          {formatPublicPrice(m.salePrice.inputPricePerMillion, catalog.currency)}
                        </dd>
                      </div>
                      <div>
                        <dt className="text-muted">{t("catalog.colOutput")}</dt>
                        <dd className="mono tnum mt-0.5 font-medium text-ink">
                          {formatPublicPrice(outputPriceFor(m), catalog.currency)}
                        </dd>
                      </div>
                      <div>
                        <dt className="text-muted">{t("catalog.colCacheRead")}</dt>
                        <dd className="mono tnum mt-0.5 font-medium text-ink">
                          {formatPublicPrice(
                            m.salePrice.cacheReadPricePerMillion,
                            catalog.currency,
                          )}
                        </dd>
                      </div>
                      {m.salePrice.costPerRequest != null ? (
                        <div>
                          <dt className="text-muted">{t("catalog.colPerRequest")}</dt>
                          <dd className="mono tnum mt-0.5 font-medium text-ink">
                            {formatPublicPrice(m.salePrice.costPerRequest, catalog.currency)}
                          </dd>
                        </div>
                      ) : null}
                    </dl>
                  </div>
                ))
              )}
            </div>
          </div>
        </Card>
      </main>

      {/* Footer */}
      <footer className="mx-auto flex max-w-6xl flex-wrap items-center justify-between gap-3 border-t border-line px-4 py-6 text-xs text-muted sm:px-6">
        <span className="flex items-center gap-1.5">
          <ShieldCheck className="h-4 w-4 text-primary" aria-hidden />
          {t("catalog.footerProofNote")}
        </span>
        <div className="flex flex-wrap items-center gap-4">
          <a href="/verify" className="font-medium text-primary hover:underline">
            {t("catalog.verifyLink")}
          </a>
          {catalog.business.helpUrl ? (
            <a
              href={catalog.business.helpUrl}
              target="_blank"
              rel="noreferrer"
              className="hover:text-ink"
            >
              {t("catalog.helpDocs")}
            </a>
          ) : null}
          <Link to="/login" className="hover:text-ink">
            {t("catalog.signIn")}
          </Link>
        </div>
      </footer>
    </div>
  );
}

function FilterPill({
  active,
  onClick,
  children,
}: {
  active: boolean;
  onClick: () => void;
  children: React.ReactNode;
}) {
  return (
    <button
      type="button"
      aria-pressed={active}
      onClick={onClick}
      className={cn(
        "inline-flex min-h-9 flex-none items-center rounded-full border px-3 py-1 text-xs font-medium whitespace-nowrap transition-colors",
        active
          ? "border-primary bg-primary-soft text-primary"
          : "border-line bg-surface text-muted hover:bg-canvas hover:text-ink",
      )}
    >
      {children}
    </button>
  );
}

/** Standalone public `/app/catalog` page with skeleton loading and disabled fallback. */
export function Catalog() {
  const { t } = useTranslation();
  const pricing = usePublicPricing();

  if (pricing.isLoading) {
    return (
      <div className="min-h-screen bg-canvas px-4 py-8 sm:px-6">
        <div className="mx-auto flex max-w-6xl flex-col gap-5">
          <Skeleton className="h-12 w-full rounded-xl" />
          <Skeleton className="h-44 w-full rounded-xl" />
          <Skeleton className="h-80 w-full rounded-xl" />
        </div>
      </div>
    );
  }

  if (pricing.data) {
    return <CatalogView catalog={pricing.data} />;
  }

  return (
    <div className="flex min-h-screen items-center justify-center bg-canvas px-4">
      <div className={cn(SURFACE, "w-full max-w-md p-6 text-center")}>
        <PageState icon={<Tags className="mx-auto h-8 w-8" strokeWidth={1.5} />}>
          <p className="font-medium text-ink">{t("catalog.unavailableTitle")}</p>
        </PageState>
        <p className="mt-1 text-sm text-muted">{t("catalog.unavailableNote")}</p>
        <div className="mt-5 flex justify-center gap-3">
          <Link
            to="/login"
            className="inline-flex min-h-10 items-center rounded-lg bg-primary px-4 py-2 text-sm font-medium text-white hover:bg-primary-hover"
          >
            {t("catalog.signIn")}
          </Link>
        </div>
      </div>
    </div>
  );
}
