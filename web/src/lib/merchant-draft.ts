import type { components } from "../api/schema";

type Schemas = components["schemas"];
export type MerchantRail = Schemas["MerchantRail"];
export type MerchantDraft = {
  apiUrl: string;
  apiKey: string;
  webhookSecret: string;
  clientId: string;
  publishableKey: string;
  sdkUrl: string;
  checkoutUrl: string;
  network: "public" | "internal";
  allowedIps: string;
  minOrderMinor: string;
  paymentMethodMode: string;
  paymentMethodTypes: string[];
  productId: string;
  epayChannel: string;
};

/** Redacted versions can seed public fields, never placeholder credentials. */
export function merchantDraft(version?: Partial<Schemas["MerchantVersion"]>): MerchantDraft {
  const opts = (version?.railOptions ?? {}) as Record<string, unknown>;
  const methods = Array.isArray(opts.paymentMethodTypes)
    ? opts.paymentMethodTypes.filter((value): value is string => typeof value === "string")
    : [];
  const methodSet = [...methods].sort().join(",");
  const storedMode = typeof opts.paymentMethodMode === "string" ? opts.paymentMethodMode : "";
  const paymentMethodMode = storedMode === "cardOnly" ? "card"
    : storedMode === "explicit" && methodSet === "alipay" ? "alipay"
    : storedMode === "explicit" && methodSet === "wechat_pay" ? "wechat_pay"
    : storedMode === "explicit" && methodSet === "alipay,card,wechat_pay" ? "card_and_cn"
    : storedMode;
  return {
    apiUrl: version?.apiUrl ?? "",
    apiKey: "",
    webhookSecret: "",
    clientId: "",
    publishableKey: version?.publishableKey ?? "",
    sdkUrl: version?.sdkUrl ?? "",
    checkoutUrl: version?.checkoutUrl ?? "",
    network: version?.destinationPolicy?.network ?? "public",
    allowedIps: version?.destinationPolicy?.allowedIps?.join("\n") ?? "",
    minOrderMinor: version?.minOrderMinor != null ? String(version.minOrderMinor) : "",
    paymentMethodMode,
    paymentMethodTypes: methods,
    productId: typeof opts.productId === "string" ? opts.productId : "",
    epayChannel: typeof opts.defaultType === "string" ? opts.defaultType : "",
  };
}

/** Match the complete rail-specific contract without transmitting hidden fields. */
export function merchantConfig(rail: MerchantRail, draft: MerchantDraft): Schemas["MerchantVersionInput"] {
  const railOptions: Record<string, unknown> = {};
  if (rail === "stripe" && draft.paymentMethodMode.trim()) {
    const mode = draft.paymentMethodMode.trim();
    const methods = mode === "card_and_cn" ? ["card", "alipay", "wechat_pay"]
      : mode === "alipay" || mode === "wechat_pay" ? [mode]
      : mode === "explicit" ? draft.paymentMethodTypes : null;
    railOptions.paymentMethodMode = mode === "card" ? "cardOnly" : methods ? "explicit" : mode;
    if (methods) railOptions.paymentMethodTypes = methods;
  }
  if ((rail === "creem" || rail === "dodo") && draft.productId.trim()) {
    railOptions.productId = draft.productId.trim();
  }
  if (rail === "epay" && draft.epayChannel.trim()) {
    railOptions.defaultType = draft.epayChannel.trim();
  }

  const rawMin = draft.minOrderMinor.trim();
  const minOrderMinor =
    rawMin !== "" && /^\d+$/.test(rawMin) && Number(rawMin) > 0 && Number.isSafeInteger(Number(rawMin))
      ? Number(rawMin)
      : undefined;

  return {
    apiUrl: draft.apiUrl.trim(),
    apiKey: draft.apiKey,
    webhookSecret: draft.webhookSecret,
    destinationPolicy:
      draft.network === "public"
        ? { network: "public" }
        : {
            network: "internal",
            allowedIps: draft.allowedIps.split(/[\s,]+/).filter(Boolean),
          },
    ...(rail === "hyperswitch"
      ? { publishableKey: draft.publishableKey.trim(), sdkUrl: draft.sdkUrl.trim() }
      : {}),
    ...(rail === "airwallex"
      ? { clientId: draft.clientId, checkoutUrl: draft.checkoutUrl.trim() }
      : {}),
    ...(rail === "epay" ? { clientId: draft.clientId.trim() } : {}),
    ...(Object.keys(railOptions).length > 0 ? { railOptions } : {}),
    ...(minOrderMinor !== undefined ? { minOrderMinor } : {}),
  };
}
