#!/usr/bin/env node
/**
 * Consumption walkthrough (issue #617): the whole customer journey against a
 * live deployment — owner invites a customer, the customer redeems and gets
 * its first key, the deployment records a manual receipt, the customer calls
 * the gateway, reads its usage back, and downloads its evidence bundle.
 *
 * Run it against an isolated local server:
 *
 *   OXSUM_BASE_URL=http://127.0.0.1:3000 \
 *   OXSUM_GATEWAY_BASE_URL=http://127.0.0.1:18080 \
 *   OXSUM_ADMIN_TOKEN=<the deployment's OXSUM_ADMIN_TOKEN> \
 *   node consumption.mjs
 *
 * The admin token is required for the two deployment-authority steps — the
 * setup invitation and the manual receipt — which is exactly the boundary the
 * walkthrough demonstrates: customers cannot mint their own membership or
 * declare money arrived. Everything else runs on customer credentials.
 *
 * What it asserts, in order:
 *   1. the deployment has a business owner (setup completes or is already done)
 *   2. the owner invites a customer; the invitation reserves the customer UUID
 *   3. the customer redeems — the answer carries its one-shown API key secret
 *   4. the deployment records a manual receipt; the wallet tops up
 *   5. the owner provisions a loopback channel + chat price — a seeded demo
 *      channel targets an unreachable upstream by design (issue #561), so the
 *      walkthrough stands its own `node:http` stub up and points a channel at
 *      it under an explicit `internal` destination policy
 *   6. the customer calls /v1/chat/completions through its key; usage answers
 *   7. /api/v1/balance reflects the settled charge; /api/v1/billing-records rows
 *   8. the customer mints + downloads its period evidence bundle, or asserts
 *      the documented open-day VALIDATION_ERROR when the day has not closed
 *   9. `verify-oxsum-bill` verifies the bundle offline (fetch disabled)
 *
 * Every step prints PASS/FAIL; any failure exits 1. No paid provider is
 * contacted — the stub upstream answers on 127.0.0.1 and is the only HTTP the
 * example serves itself. The run's last lines export `OXSUM_CUSTOMER_ID` and
 * `OXSUM_CUSTOMER_KEY` so a caller (scripts/verify-examples.sh) can hand the
 * fresh customer to the scoped-management example.
 */

import { createServer } from "node:http";
import { readFile } from "node:fs/promises";
import { configureFixtureRoute, createClient, HttpError, provisionCustomer, sessionOf } from "./bootstrap.mjs";

const BASE = (process.env.OXSUM_BASE_URL ?? "http://127.0.0.1:3000").replace(
  /\/+$/,
  "",
);
const ADMIN_TOKEN = process.env.OXSUM_ADMIN_TOKEN;
const TOPUP_MINOR = 10_000_000; // 10 credits — enough for several demo turns.
const CHANNEL_NAME = `example-${crypto.randomUUID().slice(0, 8)}`;
const STUB_MODEL = `example-chat-${crypto.randomUUID().slice(0, 8)}`;

let failures = 0;
function report(label, ok, detail) {
  console.log(`[${ok ? "PASS" : "FAIL"}] ${label}${detail ? ` — ${detail}` : ""}`);
  if (!ok) failures += 1;
  return ok;
}

const call = createClient(BASE);
const gateway = createClient(process.env.OXSUM_GATEWAY_BASE_URL ?? BASE);

async function main() {
  const setup = await provisionCustomer(call, {
    adminToken: ADMIN_TOKEN, amountMinor: TOPUP_MINOR,
    ownerEmail: process.env.OXSUM_OWNER_EMAIL,
    ownerPassword: process.env.OXSUM_OWNER_PASSWORD,
  });
  const { ownerSession, ownerEmail, ownerPassword, registration } = setup;
  const customerKey = registration.apiKey.secret;
  report("owner consent, customer invitation and exact local receipt replay", true);

  // 5 — provision a reachable upstream: the seeded demo channel points at
  // 127.0.0.1:9 on purpose so seeded traffic cannot leak, so the walkthrough
  // serves its own stub and registers a channel under an explicit `internal`
  // destination policy (loopback IP literals only — the owner reauthorizes the
  // destination on save; a public channel could never hold an HTTP loopback).
  const stub = createServer((req, res) => {
    if (req.method === "POST" && req.url === "/v1/chat/completions") {
      const chunks = [];
      req.on("data", (c) => chunks.push(c));
      req.on("end", () => {
        const promptTokens = JSON.parse(
          Buffer.concat(chunks).toString() || "{}",
        ).messages?.[0]?.content?.length ?? 6;
        res.writeHead(200, { "content-type": "application/json" });
        res.end(
          JSON.stringify({
            id: "chatcmpl-example",
            object: "chat.completion",
            created: Math.floor(Date.now() / 1000),
            model: STUB_MODEL,
            choices: [
              {
                index: 0,
                message: { role: "assistant", content: "hi" },
                finish_reason: "stop",
              },
            ],
            usage: {
              prompt_tokens: promptTokens,
              completion_tokens: 2,
              total_tokens: promptTokens + 2,
            },
          }),
        );
      });
    } else if (req.method === "GET" && req.url === "/v1/models") {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(
        JSON.stringify({ object: "list", data: [{ id: STUB_MODEL }] }),
      );
    } else {
      res.writeHead(404).end("not found");
    }
  });
  await new Promise((resolve) => stub.listen(0, "127.0.0.1", resolve));
  const stubPort = stub.address().port;
  try {
    await configureFixtureRoute(call, {
      ownerSession, organizationId: registration.organization.id,
      channelName: CHANNEL_NAME, model: STUB_MODEL,
      upstream: `http://127.0.0.1:${stubPort}/v1`,
      price: { mode: "chat", inputPricePerMillion: 1_000,
        outputPricePerMillion: 2_000, maxOutputTokens: 1_024 },
    });
    report("loopback route and explicit customer sale assignment", true);
    const model = STUB_MODEL;
    // The isolated runner supplies its private published config. Wait for a
    // read-only publication signal; never retry a paid request to test readiness.
    if (process.env.OXSUM_EXAMPLE_GATEWAY_CONFIG) {
      const deadline = Date.now() + 30_000;
      while (true) {
        const config = JSON.parse(await readFile(process.env.OXSUM_EXAMPLE_GATEWAY_CONFIG, "utf8"));
        if (config.llm?.virtualModels?.some((entry) => entry.name === model)) break;
        if (Date.now() >= deadline) throw new Error("Local gateway configuration did not publish the model");
        await new Promise((resolve) => setTimeout(resolve, 100));
      }
      while (true) {
        try {
          const response = await fetch(`http://${process.env.OXSUM_EXAMPLE_GATEWAY_INTERNAL}/v1/models`, {
            signal: AbortSignal.timeout(2_000),
          });
          const loaded = await response.json();
          if (response.ok && loaded.data?.some((entry) => entry.id === model)) break;
        } catch {
          // The private listener may still be starting or reloading its config.
        }
        if (Date.now() >= deadline) throw new Error("Local gateway did not load the published model");
        await new Promise((resolve) => setTimeout(resolve, 100));
      }
    }
    const served = await call("/v1/models", { token: customerKey });
    report(
      "the priced model is served on the gateway",
      (served.json.data ?? []).some((entry) => entry.id === model),
      model,
    );

    // 6 — the customer's key calls the gateway; usage comes back in the
    // answer.
    const turn = await gateway("/v1/chat/completions", {
      method: "POST",
      token: customerKey,
      body: {
        model,
        messages: [{ role: "user", content: "Say hi." }],
        max_tokens: 20,
      },
    }).catch((e) => e);
    if (turn instanceof HttpError) {
      report("chat completion", false, turn.message);
    } else if (turn instanceof Error) {
      throw turn;
    } else {
      const usage = turn.json?.usage ?? {};
      report(
        "chat completion returns usage",
        (usage.total_tokens ?? 0) > 0,
        `${usage.prompt_tokens}in/${usage.completion_tokens}out`,
      );
    }

    // 7 — read-back: balance and billing records reflect the settled turn.
    // /api/v1/balance is session-only, so the customer logs in for it; the
    // records take the consumption key.
    const customerLogin = await call("/api/v1/auth/login", {
      method: "POST",
      body: { email: setup.customerEmail, password: setup.customerPassword },
    });
    const customerSession = sessionOf(customerLogin);
    const bal = await call("/api/v1/balance", { session: customerSession });
    report(
      "balance reflects the top-up minus the settled charge",
      bal.json.data.availableMinor === TOPUP_MINOR - 1 && bal.json.data.reservedMinor === 0,
      `availableMinor=${bal.json.data.availableMinor}`,
    );
    const records = await call("/api/v1/billing-records?limit=5", {
      token: customerKey,
    });
    const rows = records.json.data.rows ?? [];
    report(
      "billing records carry the settled turn",
      rows.length === 1 && rows[0].kind === "usage" && rows[0].chargedMinor === 1 && rows[0].upstreamAttempts === 1,
      `${rows.length} row(s)`,
    );

    // 8 — mint the period evidence bundle. `to` must be a fully ended UTC
    // day: the walkthrough asks for the turn's own day, which is still open,
    // and asserts the named VALIDATION_ERROR the contract documents rather
    // than stepping around it — a settled-day bundle is what a deployment on
    // its second day would mint instead.
    const today = new Date().toISOString().slice(0, 10);
    const mintBundle = await call("/api/v1/org/evidence-bundles", {
      method: "POST",
      session: customerSession,
      body: { from: today, to: today },
    }).catch((e) => e);
    if (!(mintBundle instanceof HttpError)) {
      report(
        "mint period evidence bundle",
        false,
        "expected a 400 VALIDATION_ERROR on the open day, got " +
          JSON.stringify(mintBundle?.json ?? mintBundle),
      );
    } else if (mintBundle.status !== 400) {
      report("mint period evidence bundle", false, mintBundle.message);
    } else {
      report(
        "period bundle over an open day is the documented VALIDATION_ERROR",
        true,
        `HTTP ${mintBundle.status}`,
      );

      // This freshly invited customer had no turns yesterday. This empty
      // closed-day bundle exercises the export path, not today's bill.
      // demo/demo.py verifies its immediate settlement separately.
      const yesterday = new Date(Date.now() - 86400_000)
        .toISOString()
        .slice(0, 10);
      const closedBundle = await call("/api/v1/org/evidence-bundles", {
        method: "POST",
        session: customerSession,
        body: { from: yesterday, to: yesterday },
      });
      const bundleId = closedBundle.json.data.bundleId;
      const download = await call(
        `/api/v1/org/evidence-bundles/${bundleId}`,
        { session: customerSession },
      );
      const bundle = download.json.data;
      report(
        "evidence bundle over a closed day downloads",
        bundle?.organizationId === registration.organization.id,
        `bundleId=${bundleId}`,
      );

      // 9 — verify offline with the packaged verifier: no server round-trip.
      let networkAttempts = 0;
      const realFetch = globalThis.fetch;
      globalThis.fetch = () => {
        networkAttempts += 1;
        throw new Error("offline verification must not fetch");
      };
      try {
        const { verifyEvidenceBundle, listBundleManifests } = await import(
          "verify-oxsum-bill"
        );
        const manifestRows = listBundleManifests(JSON.stringify(bundle));
        // The bundle carries {keyName, publicKey, keyHash} for the operator
        // key its note signs under — the consumer checks the signature
        // against the key the bundle itself publishes (a production
        // deployment would pin that key through an out-of-band channel; the
        // check still binds the signature to whatever key the bundle
        // attests).
        const publishedKey = bundle.keyName
          ? JSON.stringify({
              keyName: bundle.keyName,
              publicKey: bundle.publicKey,
              keyHash: bundle.keyHash,
            })
          : null;
        const verdict = await verifyEvidenceBundle(
          JSON.stringify(bundle),
          registration.organization.id,
          publishedKey,
        );
        report(
          `evidence bundle verifies offline (${manifestRows.length} manifest rows)`,
          verdict.ok === true,
          verdict.detail,
        );
        report(
          "offline verification made no network call",
          networkAttempts === 0,
        );
      } finally {
        globalThis.fetch = realFetch;
      }
    }
  } finally {
    stub.close();
  }

  // Hand the fresh customer and the owner login to whatever ran the
  // walkthrough — the gate exports these lines into the other examples'
  // environment (the owner line only appears when this run registered the
  // business itself; on an initialized business the caller already knows the
  // owner it logged in as).
  console.log(`OXSUM_CUSTOMER_ID=${registration.organization.id}`);
  console.log(`OXSUM_CUSTOMER_KEY=${customerKey}`);
  if (setup.createdOwner) {
    console.log(`OXSUM_OWNER_EMAIL=${ownerEmail}`);
    console.log(`OXSUM_OWNER_PASSWORD=${ownerPassword}`);
  }

  if (failures > 0) {
    console.error(`\n${failures} assertion(s) failed.`);
    process.exit(1);
  }
  console.log("\nConsumption example: all assertions held.");
}

main().catch((error) => {
  console.error(error instanceof Error ? error.message : error);
  process.exit(1);
});
