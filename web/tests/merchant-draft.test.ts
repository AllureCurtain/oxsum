import assert from "node:assert/strict";
import test from "node:test";
import { merchantConfig, merchantDraft } from "../src/lib/merchant-draft.ts";

test("redacted versions never synthesize reusable secret placeholders", () => {
  const draft = merchantDraft({ id: "v", merchantId: "m", revision: 2, apiUrl: "https://api.example.com", publishableKey: "pk_test_fixture", sdkUrl: "https://sdk.example.com/sdk.js", checkoutUrl: null, destinationPolicy: { network: "internal", allowedIps: ["127.0.0.1"] }, source: "owner", validationStatus: "locallyValidated", createdAt: "" });
  assert.equal(draft.apiKey, ""); assert.equal(draft.webhookSecret, ""); assert.equal(draft.clientId, "");
  assert.equal(draft.publishableKey, "pk_test_fixture"); assert.equal(draft.allowedIps, "127.0.0.1");
});

test("complete merchant versions include only their rail's fields and exact secrets", () => {
  const draft = { ...merchantDraft(), apiUrl: " https://api.example.com ", apiKey: " exact secret ", webhookSecret: " webhook ", clientId: "private client", publishableKey: "pk_test_fixture", sdkUrl: "https://sdk.example.com/sdk.js", checkoutUrl: "https://checkout.example.com", allowedIps: "127.0.0.1" };
  const stripe = merchantConfig("stripe", draft);
  assert.deepEqual(stripe, { apiUrl: "https://api.example.com", apiKey: " exact secret ", webhookSecret: " webhook ", destinationPolicy: { network: "public" } });
  assert.deepEqual(merchantConfig("hyperswitch", draft), { ...stripe, publishableKey: draft.publishableKey, sdkUrl: draft.sdkUrl });
  assert.deepEqual(merchantConfig("airwallex", draft), { ...stripe, clientId: draft.clientId, checkoutUrl: draft.checkoutUrl });
  assert.deepEqual(merchantConfig("stripe", { ...draft, network: "internal", allowedIps: "127.0.0.1, ::1\n10.0.0.2" }).destinationPolicy, { network: "internal", allowedIps: ["127.0.0.1", "::1", "10.0.0.2"] });
});

test("commercial rails encode their railOptions and optional minimum order floor cleanly", () => {
  const base = { ...merchantDraft(), apiUrl: "https://api.creem.io", apiKey: "creem_key", webhookSecret: "creem_wh" };
  assert.deepEqual(merchantConfig("creem", { ...base, productId: "prod_123", minOrderMinor: "500" }), {
    apiUrl: "https://api.creem.io",
    apiKey: "creem_key",
    webhookSecret: "creem_wh",
    destinationPolicy: { network: "public" },
    railOptions: { productId: "prod_123" },
    minOrderMinor: 500,
  });
  assert.deepEqual(merchantConfig("epay", { ...base, apiUrl: "https://pay.example.cn", clientId: "1001", epayChannel: "alipay" }), {
    apiUrl: "https://pay.example.cn",
    apiKey: "creem_key",
    webhookSecret: "creem_wh",
    clientId: "1001",
    destinationPolicy: { network: "public" },
    railOptions: { defaultType: "alipay" },
  });
  assert.deepEqual(merchantConfig("stripe", { ...base, apiUrl: "https://api.stripe.com", paymentMethodMode: "card_and_cn" }), {
    apiUrl: "https://api.stripe.com",
    apiKey: "creem_key",
    webhookSecret: "creem_wh",
    destinationPolicy: { network: "public" },
    railOptions: { paymentMethodMode: "explicit", paymentMethodTypes: ["card", "alipay", "wechat_pay"] },
  });
});

test("Stripe portal choices use the checkout adapter contract and survive editing", () => {
  const choices = [
    ["automatic", { paymentMethodMode: "automatic" }],
    ["card", { paymentMethodMode: "cardOnly" }],
    ["alipay", { paymentMethodMode: "explicit", paymentMethodTypes: ["alipay"] }],
    ["wechat_pay", { paymentMethodMode: "explicit", paymentMethodTypes: ["wechat_pay"] }],
    ["card_and_cn", { paymentMethodMode: "explicit", paymentMethodTypes: ["card", "alipay", "wechat_pay"] }],
  ] as const;
  for (const [choice, expected] of choices) {
    const config = merchantConfig("stripe", { ...merchantDraft(), paymentMethodMode: choice });
    assert.deepEqual(config.railOptions, expected);
    const edited = merchantDraft({ railOptions: config.railOptions });
    assert.equal(edited.paymentMethodMode, choice);
    assert.deepEqual(merchantConfig("stripe", edited).railOptions, expected);
  }
  const custom = { paymentMethodMode: "explicit", paymentMethodTypes: ["card", "ideal"] };
  assert.deepEqual(merchantConfig("stripe", merchantDraft({ railOptions: custom })).railOptions, custom);
});
