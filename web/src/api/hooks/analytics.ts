import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { api } from "../client";
import type { components } from "../schema";

export type AnalyticsOverview = components["schemas"]["AnalyticsOverview"];
export type AnalyticsTimeseries = components["schemas"]["AnalyticsTimeseries"];
export type AnalyticsTimeseriesPoint = components["schemas"]["AnalyticsTimeseriesPoint"];
export type AnalyticsBreakdown = components["schemas"]["AnalyticsBreakdown"];
export type AnalyticsBreakdownItem = components["schemas"]["AnalyticsBreakdownItem"];
export type AnalyticsAlerts = components["schemas"]["AnalyticsAlerts"];
export type AnalyticsAlert = components["schemas"]["AnalyticsAlert"];
export type PricingPreset = components["schemas"]["PricingPreset"];
export type PricingPresetFetchPreview = components["schemas"]["PricingPresetFetchPreview"];
export type SaleBulkDeriveRequest = components["schemas"]["SaleBulkDeriveRequest"];
export type SaleBulkDeriveResult = components["schemas"]["SaleBulkDeriveResult"];
export type SaleBulkDerivePreviewRow = components["schemas"]["SaleBulkDerivePreviewRow"];
export type MarkupRoundingMode = components["schemas"]["MarkupRoundingMode"];
export type SaleBookSyncOptions = components["schemas"]["SaleBookSyncOptions"];

export type AnalyticsWindow = "24h" | "7d" | "30d";
export type BreakdownBy = "model" | "channel" | "customer";
export type BreakdownSort =
  | "marginAsc"
  | "marginDesc"
  | "revenueDesc"
  | "costDesc"
  | "requestsDesc";

function qs(params: Record<string, string | number | undefined | null>): string {
  const sp = new URLSearchParams();
  for (const [k, v] of Object.entries(params)) {
    if (v !== undefined && v !== null && v !== "") sp.set(k, String(v));
  }
  const s = sp.toString();
  return s ? `?${s}` : "";
}

/** Real-time Business revenue, upstream cost, gross margin, and cash snapshot. */
export function useBusinessAnalyticsOverview(window: AnalyticsWindow, enabled = true) {
  return useQuery({
    queryKey: ["biz-analytics-overview", window],
    queryFn: () => api<AnalyticsOverview>(`/business/analytics/overview${qs({ window })}`),
    enabled,
    staleTime: 30_000,
  });
}

/** Hourly or daily revenue, cost, margin, and token timeseries. */
export function useBusinessAnalyticsTimeseries(
  window: AnalyticsWindow,
  bucket: "hour" | "day",
  enabled = true,
) {
  return useQuery({
    queryKey: ["biz-analytics-timeseries", window, bucket],
    queryFn: () =>
      api<AnalyticsTimeseries>(`/business/analytics/timeseries${qs({ window, bucket })}`),
    enabled,
    staleTime: 30_000,
  });
}

/** Grouped revenue and margin breakdown by model, channel, or customer. */
export function useBusinessAnalyticsBreakdown(
  params: {
    by: BreakdownBy;
    window: AnalyticsWindow;
    sort?: BreakdownSort;
    limit?: number;
  },
  enabled = true,
) {
  return useQuery({
    queryKey: ["biz-analytics-breakdown", params.by, params.window, params.sort, params.limit],
    queryFn: () =>
      api<AnalyticsBreakdown>(
        `/business/analytics/breakdown${qs({
          by: params.by,
          window: params.window,
          sort: params.sort,
          limit: params.limit,
        })}`,
      ),
    enabled,
    staleTime: 30_000,
  });
}

/** Active operational alerts (negative margin, quarantined credentials, pending backlog). */
export function useBusinessAnalyticsAlerts(enabled = true) {
  return useQuery({
    queryKey: ["biz-analytics-alerts"],
    queryFn: () => api<AnalyticsAlerts>("/business/analytics/alerts"),
    enabled,
    refetchInterval: 60_000,
  });
}

/** Built-in official model pricing presets in integer minor units. */
export function usePricingPresets(
  params?: { provider?: string; q?: string },
  enabled = true,
) {
  return useQuery({
    queryKey: ["biz-pricing-presets", params?.provider ?? "", params?.q ?? ""],
    queryFn: () =>
      api<PricingPreset[]>(
        `/business/pricing-presets${qs({
          provider: params?.provider,
          q: params?.q,
        })}`,
      ),
    enabled,
    staleTime: 120_000,
  });
}

/** Preview remote official pricing preset feed diff (returns 503 if feed URL is unset). */
export function useFetchPricingPresetsPreview() {
  return useMutation({
    mutationFn: () =>
      api<PricingPresetFetchPreview>("/business/pricing-presets/fetch", {
        method: "POST",
      }),
    retry: false,
  });
}

/** Preview (`dryRun: true`) or atomically derive/publish a sale book via integer markup bps. */
export function useBulkDeriveSaleBook() {
  const client = useQueryClient();
  return useMutation({
    mutationFn: (body: SaleBulkDeriveRequest) =>
      api<SaleBulkDeriveResult>("/business/prices/bulk-derive", {
        method: "POST",
        body: body as unknown as Record<string, unknown>,
      }),
    retry: false,
    onSuccess: async (result) => {
      if (!result.applied) return;
      await Promise.all([
        client.invalidateQueries({ queryKey: ["biz-sale-books"] }),
        client.invalidateQueries({ queryKey: ["biz-sale-book"] }),
        client.invalidateQueries({ queryKey: ["public-pricing"] }),
        client.invalidateQueries({ queryKey: ["business-readiness"] }),
      ]);
    },
  });
}
