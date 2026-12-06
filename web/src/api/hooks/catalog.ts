import { useQuery } from "@tanstack/react-query";
import { api } from "../client";
import type { GatewayConnectInfo, PublicPricingCatalog } from "./types";

/**
 * Unauthenticated public model pricing directory served when
 * `public_catalog_enabled` is turned on by the operator (`404` otherwise).
 */
export function usePublicPricing(enabled = true) {
  return useQuery({
    queryKey: ["public-pricing"],
    queryFn: () => api<PublicPricingCatalog>("/public/pricing"),
    enabled,
    retry: false,
    staleTime: 60_000,
  });
}

/**
 * Resolved gateway endpoint base URLs and default/accessible model list for
 * one-click client configuration cards (`Claude Code`, `Cursor`, `Cherry Studio`,
 * SDKs, `cURL`).
 */
export function useGatewayConnectInfo(enabled = true) {
  return useQuery({
    queryKey: ["gateway-connect-info"],
    queryFn: () => api<GatewayConnectInfo>("/gateway/connect-info"),
    enabled,
    staleTime: 60_000,
  });
}
