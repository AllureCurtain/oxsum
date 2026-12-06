import { useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  Activity,
  AlertTriangle,
  CheckCircle2,
  ChevronDown,
  ChevronUp,
  Coins,
  RefreshCw,
  TrendingUp,
  Users,
} from "lucide-react";
import {
  useBusinessAnalyticsAlerts,
  useBusinessAnalyticsBreakdown,
  useBusinessAnalyticsOverview,
  useBusinessAnalyticsTimeseries,
  useDisplay,
  type AnalyticsAlert,
  type AnalyticsTimeseriesPoint,
  type AnalyticsWindow,
  type BreakdownBy,
  type BreakdownSort,
} from "../../api/hooks";
import {
  Badge,
  Banner,
  Button,
  Card,
  Cr,
  EmptyRows,
  Select,
  Skeleton,
  TableShell,
  Td,
  Tabs,
  TabsList,
  TabsTrigger,
  credits,
  type DisplayCurrency,
} from "../../components/ui";
import { cn } from "../../lib/utils";

const WINDOWS: readonly AnalyticsWindow[] = ["24h", "7d", "30d"];

function formatMarginPct(bps: number | null | undefined): string {
  if (bps == null) return "—";
  return `${(bps / 100).toFixed(1)}%`;
}

function marginTone(bps: number | null | undefined, negative?: boolean): "danger" | "warn" | "success" | "secondary" {
  if (negative || (bps != null && bps < 0)) return "danger";
  if (bps == null) return "secondary";
  if (bps < 1000) return "warn";
  return "success";
}

function alertHref(kind: AnalyticsAlert["kind"]): string {
  switch (kind) {
    case "negativeMarginModel":
    case "missingSupplierCost":
      return "#business/prices";
    case "negativeMarginCustomer":
      return "#business/customers";
    case "quarantinedCredential":
    case "unhealthyChannel":
      return "#business/channels";
    case "pendingBacklog":
      return "#business/exceptions";
  }
}

function formatBucketLabel(iso: string, bucket: "hour" | "day"): string {
  if (bucket === "hour") return iso.slice(11, 16);
  return iso.slice(5, 10);
}

function AlertsStrip() {
  const { t } = useTranslation();
  const alertsQuery = useBusinessAnalyticsAlerts();
  const alerts = alertsQuery.data?.alerts ?? [];
  const criticalCount = alerts.filter((a) => a.severity === "critical").length;
  const warnCount = alerts.filter((a) => a.severity === "warning").length;
  const infoCount = alerts.filter((a) => a.severity === "info").length;
  const [expanded, setExpanded] = useState(false);

  if (alertsQuery.isLoading) {
    return <Skeleton className="h-12 w-full rounded-xl" />;
  }
  if (alertsQuery.isError) {
    return null;
  }
  if (alerts.length === 0) {
    return (
      <div className="flex items-center gap-2 rounded-xl border border-line bg-surface px-4 py-2.5 text-xs text-muted">
        <CheckCircle2 className="h-4 w-4 text-success" aria-hidden />
        <span>{t("biz.overview.noAlerts")}</span>
      </div>
    );
  }

  return (
    <div className="rounded-xl border border-line bg-surface p-3.5 shadow-1">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <button
          type="button"
          aria-expanded={expanded}
          onClick={() => setExpanded((v) => !v)}
          className="flex min-h-9 items-center gap-2 text-left text-sm font-medium text-ink"
        >
          <AlertTriangle
            className={cn("h-4 w-4 shrink-0", criticalCount > 0 ? "text-danger" : "text-warn")}
            aria-hidden
          />
          <span>{t("biz.overview.alertsHeading", { count: alerts.length })}</span>
          <span className="flex flex-wrap gap-1.5">
            {criticalCount > 0 ? (
              <Badge tone="danger">{t("biz.overview.alertCritical", { count: criticalCount })}</Badge>
            ) : null}
            {warnCount > 0 ? (
              <Badge tone="warn">{t("biz.overview.alertWarning", { count: warnCount })}</Badge>
            ) : null}
            {infoCount > 0 ? (
              <Badge tone="secondary">{t("biz.overview.alertInfo", { count: infoCount })}</Badge>
            ) : null}
          </span>
        </button>
        <Button type="button" tone="ghost" className="min-h-8 px-2.5 py-1 text-xs" onClick={() => setExpanded((v) => !v)}>
          {expanded ? <ChevronUp className="h-3.5 w-3.5" /> : <ChevronDown className="h-3.5 w-3.5" />}
          {expanded ? t("biz.overview.collapse") : t("biz.overview.expand")}
        </Button>
      </div>

      {expanded ? (
        <ul className="mt-3 flex flex-col gap-2 border-t border-line pt-3">
          {alerts.map((alert, idx) => (
            <li
              key={`${alert.kind}-${alert.subject}-${idx}`}
              className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-line bg-canvas/60 px-3 py-2 text-xs"
            >
              <div className="flex min-w-0 flex-wrap items-center gap-2">
                <Badge
                  tone={
                    alert.severity === "critical"
                      ? "danger"
                      : alert.severity === "warning"
                        ? "warn"
                        : "secondary"
                  }
                >
                  {t(`biz.overview.severity.${alert.severity}`)}
                </Badge>
                <code className="mono font-medium text-ink">{alert.subject}</code>
                <span className="text-muted">{alert.message}</span>
              </div>
              <a
                href={alertHref(alert.kind)}
                className="shrink-0 font-medium text-primary hover:underline"
              >
                {t("biz.overview.inspect")} →
              </a>
            </li>
          ))}
        </ul>
      ) : null}
    </div>
  );
}

function RevenueCostChart({
  points,
  bucket,
  currency,
}: {
  points: AnalyticsTimeseriesPoint[];
  bucket: "hour" | "day";
  currency: DisplayCurrency | null | undefined;
}) {
  const { t } = useTranslation();
  const [hoveredIdx, setHoveredIdx] = useState<number | null>(null);

  const width = 760;
  const height = 220;
  const padLeft = 48;
  const padRight = 16;
  const padTop = 16;
  const padBottom = 28;
  const innerW = width - padLeft - padRight;
  const innerH = height - padTop - padBottom;

  const maxMinor = useMemo(() => {
    let peak = 1;
    for (const p of points) {
      if (p.revenueMinor > peak) peak = p.revenueMinor;
      if (p.upstreamCostMinor > peak) peak = p.upstreamCostMinor;
    }
    return peak;
  }, [points]);

  const hasData = points.some((p) => p.revenueMinor > 0 || p.upstreamCostMinor > 0 || p.requests > 0);
  const activePoint =
    hoveredIdx != null && points[hoveredIdx]
      ? points[hoveredIdx]
      : points[points.length - 1];

  if (!hasData || points.length === 0) {
    return (
      <div className="flex h-52 flex-col items-center justify-center rounded-lg border border-dashed border-line bg-canvas/40 text-center">
        <Activity className="mb-2 h-6 w-6 text-muted" aria-hidden />
        <p className="text-sm text-muted">{t("biz.overview.noTimeseries")}</p>
      </div>
    );
  }

  const xAt = (i: number) =>
    points.length === 1
      ? padLeft + innerW / 2
      : padLeft + (i / (points.length - 1)) * innerW;
  const yAt = (minor: number) => padTop + innerH - (minor / maxMinor) * innerH;

  const revCoords = points.map((p, i) => ({ x: xAt(i), y: yAt(p.revenueMinor) }));
  const costCoords = points.map((p, i) => ({ x: xAt(i), y: yAt(p.upstreamCostMinor) }));

  const revPath = revCoords
    .map((pt, i) => `${i === 0 ? "M" : "L"} ${pt.x.toFixed(1)} ${pt.y.toFixed(1)}`)
    .join(" ");
  const costPath = costCoords
    .map((pt, i) => `${i === 0 ? "M" : "L"} ${pt.x.toFixed(1)} ${pt.y.toFixed(1)}`)
    .join(" ");
  const revArea = `${revPath} L ${revCoords[revCoords.length - 1].x.toFixed(1)} ${(padTop + innerH).toFixed(1)} L ${revCoords[0].x.toFixed(1)} ${(padTop + innerH).toFixed(1)} Z`;

  const tickIndices =
    points.length <= 6
      ? points.map((_, i) => i)
      : [0, Math.floor((points.length - 1) / 3), Math.floor(((points.length - 1) * 2) / 3), points.length - 1];

  return (
    <div className="flex flex-col gap-3">
      {/* Legend + active point readout */}
      <div className="flex flex-wrap items-center justify-between gap-2 text-xs">
        <div className="flex flex-wrap items-center gap-4">
          <span className="inline-flex items-center gap-1.5 font-medium text-ink">
            <span className="h-2.5 w-2.5 rounded-full bg-primary" aria-hidden />
            {t("biz.overview.seriesRevenue")}
          </span>
          <span className="inline-flex items-center gap-1.5 font-medium text-muted">
            <span className="h-0.5 w-3.5 border-t-2 border-dashed border-amber-500" aria-hidden />
            {t("biz.overview.seriesCost")}
          </span>
        </div>
        {activePoint ? (
          <div className="tnum flex flex-wrap items-center gap-x-4 gap-y-1 text-muted">
            <span className="font-medium text-ink">
              {formatBucketLabel(activePoint.bucketStart, bucket)}
            </span>
            <span>
              {t("biz.overview.seriesRevenue")}: <Cr minor={activePoint.revenueMinor} currency={currency} />
            </span>
            <span>
              {t("biz.overview.seriesCost")}: <Cr minor={activePoint.upstreamCostMinor} currency={currency} />
            </span>
            <span>
              {t("biz.overview.kpiMargin")}: <Cr minor={activePoint.grossMarginMinor} currency={currency} />
            </span>
          </div>
        ) : null}
      </div>

      <svg
        viewBox={`0 0 ${width} ${height}`}
        className="h-56 w-full overflow-visible"
        role="img"
        aria-label={t("biz.overview.chartTitle")}
      >
        {/* Horizontal gridlines */}
        {[0, 0.5, 1].map((frac) => {
          const y = padTop + innerH - frac * innerH;
          const labelVal = Math.round(maxMinor * frac);
          return (
            <g key={frac}>
              <line
                x1={padLeft}
                x2={width - padRight}
                y1={y}
                y2={y}
                stroke="currentColor"
                className="text-line"
                strokeDasharray={frac === 0 ? undefined : "3 3"}
              />
              <text
                x={padLeft - 6}
                y={y + 3}
                textAnchor="end"
                className="fill-muted text-[10px] tabular-nums"
              >
                {credits(labelVal)}
              </text>
            </g>
          );
        })}

        {/* Revenue area & line */}
        <path d={revArea} fill="var(--color-primary)" fillOpacity={0.1} />
        <path
          d={revPath}
          fill="none"
          stroke="var(--color-primary)"
          strokeWidth={2}
          strokeLinejoin="round"
          strokeLinecap="round"
        />

        {/* Upstream cost dashed line */}
        <path
          d={costPath}
          fill="none"
          stroke="#d97706"
          strokeWidth={1.75}
          strokeDasharray="5 4"
          strokeLinejoin="round"
          strokeLinecap="round"
        />

        {/* X axis ticks */}
        {tickIndices.map((idx) => (
          <text
            key={idx}
            x={xAt(idx)}
            y={height - 6}
            textAnchor="middle"
            className="fill-muted text-[10px] tabular-nums"
          >
            {formatBucketLabel(points[idx].bucketStart, bucket)}
          </text>
        ))}

        {/* Interactive hover vertical marker & point targets */}
        {hoveredIdx != null && revCoords[hoveredIdx] ? (
          <g pointerEvents="none">
            <line
              x1={revCoords[hoveredIdx].x}
              x2={revCoords[hoveredIdx].x}
              y1={padTop}
              y2={padTop + innerH}
              stroke="currentColor"
              className="text-muted/50"
            />
            <circle
              cx={revCoords[hoveredIdx].x}
              cy={revCoords[hoveredIdx].y}
              r={4}
              fill="var(--color-primary)"
            />
            <circle
              cx={costCoords[hoveredIdx].x}
              cy={costCoords[hoveredIdx].y}
              r={4}
              fill="#d97706"
            />
          </g>
        ) : null}

        {points.map((p, i) => {
          const sliceW = points.length === 1 ? innerW : innerW / (points.length - 1);
          const xStart = i === 0 ? padLeft : xAt(i) - sliceW / 2;
          return (
            <rect
              key={p.bucketStart}
              x={xStart}
              y={padTop}
              width={sliceW}
              height={innerH}
              fill="transparent"
              onMouseEnter={() => setHoveredIdx(i)}
              onMouseLeave={() => setHoveredIdx(null)}
            />
          );
        })}
      </svg>
    </div>
  );
}

/** Real-Time Margin & Operations Dashboard (`#business/overview`). */
export function BusinessOverview() {
  const { t } = useTranslation();
  const display = useDisplay();
  const [window, setWindow] = useState<AnalyticsWindow>("7d");
  const [breakdownBy, setBreakdownBy] = useState<BreakdownBy>("model");
  const [sort, setSort] = useState<BreakdownSort>("marginAsc");

  const bucket: "hour" | "day" = window === "24h" ? "hour" : "day";

  const overview = useBusinessAnalyticsOverview(window);
  const timeseries = useBusinessAnalyticsTimeseries(window, bucket);
  const breakdown = useBusinessAnalyticsBreakdown({
    by: breakdownBy,
    window,
    sort,
    limit: 25,
  });

  const o = overview.data;
  const totalTokens = o ? o.totalInputTokens + o.totalOutputTokens : 0;

  function refreshAll() {
    void overview.refetch();
    void timeseries.refetch();
    void breakdown.refetch();
  }

  return (
    <div className="flex flex-col gap-5">
      {/* Toolbar */}
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h2 className="text-xl font-bold">{t("biz.overview.title")}</h2>
          <p className="mt-0.5 text-sm text-muted">{t("biz.overview.subtitle")}</p>
        </div>
        <div className="flex flex-wrap items-center gap-2">
          <div
            role="group"
            aria-label={t("biz.overview.windowLabel")}
            className="inline-flex rounded-lg border border-line bg-surface p-0.5"
          >
            {WINDOWS.map((w) => {
              const active = window === w;
              return (
                <button
                  key={w}
                  type="button"
                  aria-pressed={active}
                  onClick={() => setWindow(w)}
                  className={cn(
                    "min-h-8 rounded-md px-3 py-1 text-xs font-medium transition-colors",
                    active ? "bg-primary text-white" : "text-muted hover:text-ink",
                  )}
                >
                  {t(`biz.overview.windows.${w}`)}
                </button>
              );
            })}
          </div>
          <Button
            type="button"
            tone="ghost"
            className="min-h-9 px-3 py-1.5 text-xs"
            onClick={refreshAll}
            disabled={overview.isFetching || timeseries.isFetching}
          >
            <RefreshCw className={cn("h-3.5 w-3.5", overview.isFetching && "animate-spin")} />
            {t("common.refresh")}
          </Button>
        </div>
      </div>

      <AlertsStrip />

      {overview.isError ? (
        <Banner tone="error">{t("biz.loadError")}</Banner>
      ) : null}

      {/* 4 primary KPI cards */}
      <div className="grid grid-cols-1 gap-3.5 sm:grid-cols-2 xl:grid-cols-4">
        <Card>
          <div className="flex items-start justify-between gap-2">
            <div className="min-w-0">
              <p className="text-xs font-medium text-muted">{t("biz.overview.kpiRevenue")}</p>
              {o ? (
                <>
                  <p className="tnum mt-1.5 text-2xl font-bold tracking-tight text-ink">
                    <Cr minor={o.totalRevenueMinor} currency={display} />
                  </p>
                  <p className="tnum mt-1 text-xs text-muted">
                    {t("biz.overview.collectedCash")}: <Cr minor={o.collectedCashMinor} />
                  </p>
                </>
              ) : (
                <Skeleton className="mt-2 h-8 w-28" />
              )}
            </div>
            <span className="flex h-9 w-9 shrink-0 items-center justify-center rounded-lg bg-primary-soft text-primary">
              <Coins className="h-4 w-4" aria-hidden />
            </span>
          </div>
        </Card>

        <Card>
          <div className="flex items-start justify-between gap-2">
            <div className="min-w-0">
              <p className="text-xs font-medium text-muted">{t("biz.overview.kpiCost")}</p>
              {o ? (
                <>
                  <p className="tnum mt-1.5 text-2xl font-bold tracking-tight text-ink">
                    <Cr minor={o.upstreamCostMinor} currency={display} />
                  </p>
                  <p className="mt-1 text-xs text-muted">
                    {o.untrackedCostTurns > 0 ? (
                      <Badge tone="warn">
                        {t("biz.overview.untrackedCount", { count: o.untrackedCostTurns })}
                      </Badge>
                    ) : (
                      t("biz.overview.allTurnsTracked")
                    )}
                  </p>
                </>
              ) : (
                <Skeleton className="mt-2 h-8 w-28" />
              )}
            </div>
            <span className="flex h-9 w-9 shrink-0 items-center justify-center rounded-lg bg-amber-500/10 text-amber-600">
              <Activity className="h-4 w-4" aria-hidden />
            </span>
          </div>
        </Card>

        <Card>
          <div className="flex items-start justify-between gap-2">
            <div className="min-w-0">
              <p className="text-xs font-medium text-muted">{t("biz.overview.kpiMargin")}</p>
              {o ? (
                <>
                  <div className="mt-1.5 flex flex-wrap items-center gap-2">
                    <p className="tnum text-2xl font-bold tracking-tight text-ink">
                      <Cr minor={o.grossMarginMinor} currency={display} />
                    </p>
                    <Badge tone={marginTone(o.grossMarginBps)}>
                      {formatMarginPct(o.grossMarginBps)}
                    </Badge>
                  </div>
                  <p className="tnum mt-1 text-xs text-muted">
                    {t("biz.overview.openHolds")}: <Cr minor={o.currentOpenHoldMinor} />
                  </p>
                </>
              ) : (
                <Skeleton className="mt-2 h-8 w-28" />
              )}
            </div>
            <span className="flex h-9 w-9 shrink-0 items-center justify-center rounded-lg bg-primary-soft text-primary">
              <TrendingUp className="h-4 w-4" aria-hidden />
            </span>
          </div>
        </Card>

        <Card>
          <div className="flex items-start justify-between gap-2">
            <div className="min-w-0">
              <p className="text-xs font-medium text-muted">{t("biz.overview.kpiTraffic")}</p>
              {o ? (
                <>
                  <p className="tnum mt-1.5 text-2xl font-bold tracking-tight text-ink">
                    {o.totalRequests.toLocaleString()}
                  </p>
                  <p className="tnum mt-1 text-xs text-muted">
                    {t("biz.overview.activeCustomers", { count: o.activeCustomers })} ·{" "}
                    {totalTokens.toLocaleString()} {t("common.tokens")}
                    {o.errorRequests > 0 ? ` · ${o.errorRequests} err` : ""}
                  </p>
                </>
              ) : (
                <Skeleton className="mt-2 h-8 w-28" />
              )}
            </div>
            <span className="flex h-9 w-9 shrink-0 items-center justify-center rounded-lg bg-primary-soft text-primary">
              <Users className="h-4 w-4" aria-hidden />
            </span>
          </div>
        </Card>
      </div>

      {/* Dual-series trend chart */}
      <Card title={t("biz.overview.chartTitle")}>
        {timeseries.isLoading ? (
          <Skeleton className="h-56 w-full" />
        ) : timeseries.isError ? (
          <Banner tone="error">{t("biz.loadError")}</Banner>
        ) : (
          <RevenueCostChart
            points={timeseries.data?.points ?? []}
            bucket={timeseries.data?.bucket ?? bucket}
            currency={display}
          />
        )}
      </Card>

      {/* 3-Tab Breakdown Table */}
      <Card
        title={t("biz.overview.breakdownTitle")}
        actions={
          <Select
            aria-label={t("biz.overview.sortLabel")}
            value={sort}
            onChange={(e) => setSort(e.target.value as BreakdownSort)}
            className="h-9 text-xs"
          >
            <option value="marginAsc">{t("biz.overview.sort.marginAsc")}</option>
            <option value="marginDesc">{t("biz.overview.sort.marginDesc")}</option>
            <option value="revenueDesc">{t("biz.overview.sort.revenueDesc")}</option>
            <option value="costDesc">{t("biz.overview.sort.costDesc")}</option>
            <option value="requestsDesc">{t("biz.overview.sort.requestsDesc")}</option>
          </Select>
        }
      >
        <div className="flex flex-col gap-4">
          <Tabs
            value={breakdownBy}
            onValueChange={(v) => setBreakdownBy(v as BreakdownBy)}
          >
            <TabsList variant="pill">
              <TabsTrigger value="model">{t("biz.overview.by.model")}</TabsTrigger>
              <TabsTrigger value="channel">{t("biz.overview.by.channel")}</TabsTrigger>
              <TabsTrigger value="customer">{t("biz.overview.by.customer")}</TabsTrigger>
            </TabsList>
          </Tabs>

          {breakdown.isError ? (
            <Banner tone="error">{t("biz.loadError")}</Banner>
          ) : (
            <TableShell
              density="compact"
              sticky={false}
              loading={breakdown.isLoading ? 5 : 0}
              head={[
                t(`biz.overview.by.${breakdownBy}`),
                { label: t("biz.overview.colRequests"), align: "right" },
                { label: t("biz.overview.colRevenue"), align: "right" },
                { label: t("biz.overview.colCost"), align: "right" },
                { label: t("biz.overview.colMargin"), align: "right" },
                { label: t("biz.overview.colUntracked"), align: "right" },
              ]}
            >
              {!breakdown.isLoading &&
                (breakdown.data?.items ?? []).map((item) => (
                  <tr
                    key={item.key}
                    className={item.negativeMargin ? "bg-danger/5" : undefined}
                  >
                    <td className="py-2 pr-3">
                      <div className="flex flex-wrap items-center gap-1.5">
                        <span className="font-medium text-ink">{item.label || item.key}</span>
                        {item.negativeMargin ? (
                          <Badge tone="danger">{t("biz.overview.lossBadge")}</Badge>
                        ) : null}
                      </div>
                    </td>
                    <Td mono align="right">
                      {item.requests.toLocaleString()}
                      {item.errorRequests > 0 ? (
                        <span className="ml-1 text-danger">({item.errorRequests} err)</span>
                      ) : null}
                    </Td>
                    <Td mono align="right">
                      <Cr minor={item.revenueMinor} currency={display} />
                    </Td>
                    <Td mono align="right">
                      <Cr minor={item.upstreamCostMinor} currency={display} />
                    </Td>
                    <Td mono align="right">
                      <span className="inline-flex items-center gap-1.5">
                        <Cr minor={item.grossMarginMinor} currency={display} />
                        <Badge tone={marginTone(item.grossMarginBps, item.negativeMargin)}>
                          {formatMarginPct(item.grossMarginBps)}
                        </Badge>
                      </span>
                    </Td>
                    <Td mono align="right">
                      {item.untrackedCostTurns > 0 ? item.untrackedCostTurns : "—"}
                    </Td>
                  </tr>
                ))}

              {!breakdown.isLoading && (breakdown.data?.items.length ?? 0) === 0 ? (
                <EmptyRows colSpan={6} icon={<Activity />}>
                  {t("biz.overview.noBreakdown")}
                </EmptyRows>
              ) : null}
            </TableShell>
          )}
        </div>
      </Card>
    </div>
  );
}
