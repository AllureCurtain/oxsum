import { useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { api } from "../api/client";
import type { components } from "../api/schema";
import { Banner, Button, Card, Field, Skeleton, TableShell, Td, TextInput } from "./ui";

import { RequestCorrection } from "./RequestCorrection";

type Receipt = components["schemas"]["ChargeReceipt"];
const credits = (n: number | null) =>
  n == null ? "Not recorded" : `${(n / 1_000_000).toFixed(6)} credits`;

/** A deliberately allowlisted readable export, identical for staff and customers. */
export function receiptText(r: Receipt): string {
  return [
    "oxsum charge receipt", `Request: ${r.requestId}`, `Settlement: ${r.entryId ?? "Pending"}`,
    `Hash: ${r.contentHash ?? "Pending"}`, `Execution observation: ${r.executionState}`,
    `Financial outcome: ${r.financialState}; kind: ${r.settlementKind ?? "Not recorded"}; operation lifecycle: ${r.operationState ?? "Not recorded"}`, `Requested / served model: ${r.requestedModel} / ${r.servedModel ?? "Not recorded"}`,
    `Admission / terminal: ${r.createdAt ?? "Not recorded"} / ${r.completedAt ?? "Not recorded"}`,
    `Policy: ${r.policy}`, `Usage basis: ${r.usageBasis}`,
    ...(r.recovery ? [`Evidence state: ${r.recovery.state}; execution observation: ${r.recovery.terminalObservation ?? "Executing"}`, `Evidence deadline: ${r.recovery.deadline ?? "Starts after terminal observation"}; financial close: ${r.recovery.closedAt ?? "Pending"}`, `Provider quantities: input=${r.recovery.observed.input ?? "Unknown"}; output=${r.recovery.observed.output ?? "Unknown"}; cached=${r.recovery.observed.cached ?? "Unknown"}; reasoning=${r.recovery.observed.reasoning ?? "Unknown"}`, `Waived: ${r.recovery.waived.map(value => value.replaceAll("_", " ")).join(", ") || "None recorded"}; closure: ${r.recovery.closeReason ?? "Pending"}`, `Supplier cost: ${r.recovery.supplierCostKnown ? "Historical estimate available" : "Unknown; zero customer charge does not establish zero consumption"}`] : []),
    `Price version: ${r.priceVersion ?? "Not recorded"}; sale version: ${r.saleVersion ?? "Not recorded"}; sale digest: ${r.saleDigest ?? "Not recorded"}`,
    `Ceiling: ${credits(r.ceilingMinor)}`, `Charge: ${credits(r.chargedMinor)}`,
    `Wallet pools: ${credits(r.walletChargedMinor)}; subscription: ${credits(r.subscriptionChargedMinor)}`,
    `Source-linked credits: ${credits(r.correctedMinor)}; net charge: ${credits(r.netChargedMinor)}`,
    ...r.corrections.map(c => `Correction ${c.id}: ${credits(c.amountMinor)}; ${c.reason}; credit ${c.entryId} hash ${c.contentHash}; ${c.createdAt}`),
    `Unused ceiling released: ${credits(r.releasedMinor)}`, `Discount: ${r.discountPercent ?? 0}%`, r.rounding,
    ...r.lines.map(l => `${l.item}: ${l.units} units × ${l.pricePerMillion} credit minor units / million`),
    "Ledger order (other operations can occur between these entries):",
    ...r.ledger.map(l => `#${l.index} ${l.bookedOn} ${l.entryId} ${l.pool}: reserved ${credits(l.reservedMinor)}, reservation release ${credits(l.releasedMinor)}, settled effect ${credits(l.settledEffectMinor)}`),
    "Attempt observations:", ...r.attempts.map(a => `${a.attemptId} ${a.externalId ?? "No provider ID"}: ${a.status}, ${a.startedAt} — ${a.completedAt ?? "Open"}`),
    ...r.diagnostics, "Verification checks recorded entry inclusion and supported arithmetic, not provider truth or service delivery. Retain the hash and independently trusted log head.",
  ].join("\n");
}

function formatMinorCredits(
  n: number | null,
  notRecordedLabel: string,
  unitLabel: string,
): string {
  return n == null ? notRecordedLabel : `${(n / 1_000_000).toFixed(6)} ${unitLabel}`;
}

export function ChargeReceiptContent({
  identifier,
  customerId,
  business = false,
}: {
  identifier: string;
  customerId?: string;
  business?: boolean;
}) {
  const { t } = useTranslation();
  const endpoint = business
    ? "/business/charge-receipt"
    : customerId
      ? `/business/customers/${customerId}/charge-receipt`
      : "/charge-receipt";

  const query = useQuery({
    queryKey: ["charge-receipt", endpoint, identifier],
    enabled: identifier !== "",
    retry: false,
    refetchInterval: (q) =>
      q.state.data?.receipt.recovery && q.state.data.receipt.recovery.state !== "closed"
        ? 5_000
        : false,
    queryFn: async () => {
      if (business) {
        return api<{
          organizationId: string;
          customerName: string;
          receipt: Receipt;
          supplierAttempts?: components["schemas"]["BusinessSupplierAttempt"][];
        }>(`${endpoint}?identifier=${encodeURIComponent(identifier)}`);
      }
      return {
        organizationId: customerId,
        customerName: undefined,
        supplierAttempts: undefined,
        receipt: await api<Receipt>(`${endpoint}?identifier=${encodeURIComponent(identifier)}`),
      };
    },
  });

  const [proofError, setProofError] = useState("");
  const r = query.data?.receipt;
  const resolvedCustomer = query.data?.organizationId;
  const notRecorded = t("chargeReceipt.notRecorded");
  const unknownLabel = t("chargeReceipt.unknown");
  const pendingLabel = t("chargeReceipt.pending");
  const noneLabel = t("chargeReceipt.noneRecorded");
  const unit = t("chargeReceipt.creditsUnit");
  const fmt = (n: number | null) => formatMinorCredits(n, notRecorded, unit);

  async function exportProof() {
    if (!r?.entryId || !resolvedCustomer) return;
    try {
      setProofError("");
      const bundle = await api<Record<string, unknown>>(
        `/business/customers/${resolvedCustomer}/charge-receipt/proof?identifier=${encodeURIComponent(r.entryId)}`,
      );
      const url = URL.createObjectURL(
        new Blob([JSON.stringify(bundle, null, 2)], { type: "application/json" }),
      );
      const a = document.createElement("a");
      a.href = url;
      a.download = `charge-proof-${r.requestId}.json`;
      a.click();
      URL.revokeObjectURL(url);
    } catch (error) {
      setProofError(error instanceof Error ? error.message : t("chargeReceipt.proofExportError"));
    }
  }

  function download() {
    if (!r) return;
    const url = URL.createObjectURL(new Blob([receiptText(r)], { type: "text/plain;charset=utf-8" }));
    const a = document.createElement("a");
    a.href = url;
    a.download = `charge-${r.requestId}.txt`;
    a.click();
    URL.revokeObjectURL(url);
  }

  if (query.isFetching && !r) return <Skeleton className="h-28 w-full" />;
  if (query.error) {
    return (
      <Banner tone="error">
        {query.error instanceof Error ? query.error.message : t("chargeReceipt.loadError")}
      </Banner>
    );
  }
  if (!r) return null;

  return (
    <div className="flex flex-col gap-4">
      <div className="flex flex-wrap items-center gap-3">
        <Button type="button" onClick={download}>
          {t("chargeReceipt.exportReceipt")}
        </Button>
        {r.entryId && !resolvedCustomer ? (
          <a className="text-sm font-medium text-primary hover:underline" href={`/verify?entry=${r.entryId}`}>
            {t("chargeReceipt.verifyEvidence")}
          </a>
        ) : null}
        {r.entryId && resolvedCustomer ? (
          <>
            <Button type="button" onClick={() => void exportProof()}>
              {t("chargeReceipt.exportProof")}
            </Button>
            <a className="text-sm font-medium text-primary hover:underline" href="/verify" target="_blank" rel="noreferrer">
              {t("chargeReceipt.openVerifier")}
            </a>
          </>
        ) : null}
      </div>

      {query.data?.customerName ? (
        <p className="text-sm">
          {t("chargeReceipt.customer")}: {query.data.customerName} ·{" "}
          <span className="font-mono text-xs">{resolvedCustomer}</span>
        </p>
      ) : null}
      {resolvedCustomer && r.entryId ? (
        <p className="text-xs text-muted">
          {t("chargeReceipt.pasteHint")}:{" "}
          <span className="break-all font-mono text-ink">{r.contentHash}</span>
        </p>
      ) : null}
      {proofError ? <Banner tone="error">{proofError}</Banner> : null}

      <dl className="grid grid-cols-1 gap-3 text-sm sm:grid-cols-2">
        {[
          [t("chargeReceipt.fields.request"), r.requestId],
          [t("chargeReceipt.fields.executionState"), r.executionState],
          [t("chargeReceipt.fields.operationState"), r.operationState ?? notRecorded],
          [t("chargeReceipt.fields.settlementKind"), r.settlementKind ?? notRecorded],
          [t("chargeReceipt.fields.financialState"), r.financialState],
          [t("chargeReceipt.fields.models"), `${r.requestedModel} / ${r.servedModel ?? notRecorded}`],
          [t("chargeReceipt.fields.admission"), r.createdAt ?? notRecorded],
          [t("chargeReceipt.fields.terminal"), r.completedAt ?? notRecorded],
          [t("chargeReceipt.fields.ceiling"), fmt(r.ceilingMinor)],
          [t("chargeReceipt.fields.totalCharge"), fmt(r.chargedMinor)],
          [t("chargeReceipt.fields.corrected"), fmt(r.correctedMinor)],
          [t("chargeReceipt.fields.netCharge"), fmt(r.netChargedMinor)],
          [t("chargeReceipt.fields.walletCharge"), fmt(r.walletChargedMinor)],
          [t("chargeReceipt.fields.subscriptionCharge"), fmt(r.subscriptionChargedMinor)],
          [t("chargeReceipt.fields.released"), fmt(r.releasedMinor)],
          [t("chargeReceipt.fields.usageBasis"), r.usageBasis],
        ].map(([label, value]) => (
          <div key={label}>
            <dt className="text-xs text-muted">{label}</dt>
            <dd className="break-all font-mono text-xs text-ink">{value}</dd>
          </div>
        ))}
      </dl>

      {r.corrections.length ? (
        <TableShell
          density="compact"
          sticky={false}
          head={[
            t("chargeReceipt.corrCols.correction"),
            t("chargeReceipt.corrCols.recordedAt"),
            t("chargeReceipt.corrCols.credit"),
            t("chargeReceipt.corrCols.reason"),
            t("chargeReceipt.corrCols.hash"),
          ]}
        >
          {r.corrections.map((c) => (
            <tr key={c.id}>
              <Td mono>{c.entryId}</Td>
              <td>{c.createdAt}</td>
              <Td mono align="right">{fmt(c.amountMinor)}</Td>
              <td>{c.reason}</td>
              <Td mono>{c.contentHash}</Td>
            </tr>
          ))}
        </TableShell>
      ) : null}

      {resolvedCustomer && r.entryId ? (
        <RequestCorrection
          key={`${resolvedCustomer}:${r.entryId}`}
          customerId={resolvedCustomer}
          sourceEntryId={r.entryId}
          onApplied={() => void query.refetch()}
        />
      ) : null}

      {r.recovery ? (
        <section className="flex flex-col gap-1.5 rounded-lg border border-line bg-canvas/50 p-3 text-xs" aria-label={t("chargeReceipt.recoveryTitle")}>
          <h3 className="font-semibold text-ink">
            {t("chargeReceipt.recoveryTitle")} · {r.recovery.state}
          </h3>
          <p className="text-muted">
            {t("chargeReceipt.recoveryObs", {
              terminal: r.recovery.terminalObservation ?? t("chargeReceipt.executing"),
              closed: r.recovery.closedAt ?? pendingLabel,
            })}
          </p>
          <p className="text-muted">
            {t("chargeReceipt.recoveryDeadline", {
              deadline: r.recovery.deadline ?? t("chargeReceipt.afterTerminal"),
            })}{" "}
            {r.recovery.closeReason?.replaceAll("_", " ")}
          </p>
          <p className="text-muted">
            {t("chargeReceipt.recoveryObserved", {
              input: r.recovery.observed.input ?? unknownLabel,
              output: r.recovery.observed.output ?? unknownLabel,
              cached: r.recovery.observed.cached ?? unknownLabel,
              reasoning: r.recovery.observed.reasoning ?? unknownLabel,
            })}
          </p>
          <p className="text-muted">
            {t("chargeReceipt.recoveryWaived", {
              waived: r.recovery.waived.map((value) => value.replaceAll("_", " ")).join(", ") || noneLabel,
              invalid: r.recovery.observed.invalid.map((value) => value.replaceAll("_", " ")).join(", ") || noneLabel,
            })}
          </p>
          <p className="text-muted">
            {r.recovery.supplierCostKnown
              ? t("chargeReceipt.supplierCostKnown")
              : t("chargeReceipt.supplierCostUnknown")}
          </p>
        </section>
      ) : null}

      <p className="text-xs text-muted">{r.policy}</p>
      <p className="break-all text-xs text-muted">
        {t("chargeReceipt.versionLine", {
          priceVersion: r.priceVersion ?? notRecorded,
          saleVersion: r.saleVersion ?? notRecorded,
          saleDigest: r.saleDigest ?? notRecorded,
        })}
      </p>

      <TableShell
        density="compact"
        sticky={false}
        head={[
          t("chargeReceipt.lineCols.dimension"),
          { label: t("chargeReceipt.lineCols.units"), align: "right" },
          { label: t("chargeReceipt.lineCols.rate"), align: "right" },
        ]}
      >
        {r.lines.map((l, i) => (
          <tr key={i}>
            <td>{l.item}</td>
            <Td mono align="right">{l.units}</Td>
            <Td mono align="right">{l.pricePerMillion}</Td>
          </tr>
        ))}
      </TableShell>

      <p className="text-xs text-muted">
        {t("chargeReceipt.discountLine", {
          percent: r.discountPercent ?? 0,
          rounding: r.rounding,
        })}
      </p>

      <TableShell
        density="compact"
        sticky={false}
        head={[
          t("chargeReceipt.ledgerCols.position"),
          t("chargeReceipt.ledgerCols.day"),
          t("chargeReceipt.ledgerCols.pool"),
          { label: t("chargeReceipt.ledgerCols.reserved"), align: "right" },
          { label: t("chargeReceipt.ledgerCols.released"), align: "right" },
          { label: t("chargeReceipt.ledgerCols.settled"), align: "right" },
        ]}
      >
        {r.ledger.map((l, i) => (
          <tr key={i}>
            <Td mono>#{l.index}</Td>
            <td>{l.bookedOn}</td>
            <td>{l.pool}</td>
            <Td mono align="right">{fmt(l.reservedMinor)}</Td>
            <Td mono align="right">{fmt(l.releasedMinor)}</Td>
            <Td mono align="right">{fmt(l.settledEffectMinor)}</Td>
          </tr>
        ))}
      </TableShell>

      {r.attempts.length > 0 ? (
        <TableShell
          density="compact"
          sticky={false}
          head={[
            t("chargeReceipt.attemptCols.attempt"),
            t("chargeReceipt.attemptCols.providerId"),
            t("chargeReceipt.attemptCols.observation"),
            t("chargeReceipt.attemptCols.started"),
            t("chargeReceipt.attemptCols.completed"),
          ]}
        >
          {r.attempts.map((a) => (
            <tr key={a.attemptId}>
              <Td mono>{a.attemptId}</Td>
              <Td mono>{a.externalId ?? notRecorded}</Td>
              <td>{a.status}</td>
              <td>{a.startedAt}</td>
              <td>{a.completedAt ?? notRecorded}</td>
            </tr>
          ))}
        </TableShell>
      ) : null}

      {query.data?.supplierAttempts ? (
        <section aria-label={t("chargeReceipt.supplierAttempts")}>
          <h3 className="mb-2 text-sm font-semibold">{t("chargeReceipt.supplierAttempts")}</h3>
          <TableShell
            density="compact"
            sticky={false}
            head={[
              t("chargeReceipt.attemptCols.attempt"),
              t("common.channel"),
              t("chargeReceipt.attemptCols.supplierModel"),
              t("chargeReceipt.attemptCols.protocol"),
              t("chargeReceipt.attemptCols.observation"),
            ]}
          >
            {query.data.supplierAttempts.map((a) => (
              <tr key={a.attemptId}>
                <Td mono>{a.attemptId}</Td>
                <td>{a.channel}</td>
                <Td mono>{a.upstreamModel ?? notRecorded}</Td>
                <td>{a.protocol ?? notRecorded}</td>
                <td>{a.status}</td>
              </tr>
            ))}
          </TableShell>
          {query.data.supplierAttempts.map((a) => (
            <details key={a.attemptId} className="mt-2">
              <summary className="cursor-pointer text-xs text-primary">
                {t("chargeReceipt.usageEvidence")} · {a.attemptId}
              </summary>
              <pre className="overflow-x-auto text-xs">{JSON.stringify(a.usageJson, null, 2)}</pre>
            </details>
          ))}
        </section>
      ) : null}

      {r.diagnostics.length > 0 ? (
        <ul className="list-disc pl-4 text-xs text-muted">
          {r.diagnostics.map((d) => (
            <li key={d}>{d}</li>
          ))}
        </ul>
      ) : null}

      <p className="text-xs text-muted">{t("chargeReceipt.disclaimer")}</p>
    </div>
  );
}

export function ChargeReceiptLookup({ customerId, business = false }: { customerId?: string; business?: boolean }) {
  const { t } = useTranslation();
  const [identifier, setIdentifier] = useState("");
  const [active, setActive] = useState("");

  return (
    <Card title={t("chargeReceipt.title")}>
      <form
        className="flex flex-col gap-4 sm:flex-row sm:items-end"
        onSubmit={(e) => {
          e.preventDefault();
          const next = identifier.trim();
          setActive(next);
        }}
      >
        <Field label={t("chargeReceipt.identifierLabel")}>
          <TextInput
            value={identifier}
            onChange={(e) => setIdentifier(e.target.value)}
            maxLength={256}
            required
          />
        </Field>
        <Button type="submit" disabled={!identifier.trim()}>
          {t("chargeReceipt.findButton")}
        </Button>
      </form>
      <p className="mt-3 text-xs text-muted">{t("chargeReceipt.intro")}</p>
      {active ? (
        <div className="mt-4 border-t border-line pt-4">
          <ChargeReceiptContent
            key={`${customerId ?? ""}:${business}:${active}`}
            identifier={active}
            customerId={customerId}
            business={business}
          />
        </div>
      ) : null}
    </Card>
  );
}
