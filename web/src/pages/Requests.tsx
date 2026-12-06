import { useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { ArrowLeftRight, ChevronDown, Search, ShieldCheck } from "lucide-react";
import { useSearchParams } from "react-router-dom";
import { settlementOutcome } from "../lib/kinds";
import { useBillingRecords, useDisplay, useKeys, useRequestLog } from "../api/hooks";
import { useSharedBillingSocket } from "../api/ws";
import { ChargeReceiptContent, ChargeReceiptLookup } from "../components/ChargeReceipt";
import {
  Badge,
  Banner,
  Button,
  Card,
  CopyButton,
  Cr,
  EmptyRows,
  Field,
  PageState,
  Sheet,
  SheetContent,
  SheetDescription,
  SheetHeader,
  SheetTitle,
  StatChip,
  StatusBadge,
  TableShell,
  Td,
  TextInput,
} from "../components/ui";

interface SelectedRequest {
  requestId: string;
  entryId?: string | null;
  model: string;
  modelServed?: string | null;
  channel?: string | null;
  status: string;
  kind?: string | null;
  bookedOn?: string | null;
  ttftMs?: number | null;
  totalMs?: number | null;
  inputTokens: number;
  outputTokens: number;
  cachedTokens?: number | null;
  chargedMinor: number;
  keyLabel?: string | null;
  errorMessage?: string | null;
}

/**
 * Request analytics (issue #505): per-request operational search with key, model,
 * channel, time, status, and minimum charge filters, opening the shared detail drawer.
 */
function RequestSearch({ onInspect }: { onInspect: (row: SelectedRequest) => void }) {
  const { t } = useTranslation();
  const display = useDisplay();
  const [keyId, setKeyId] = useState("");
  const [model, setModel] = useState("");
  const [channel, setChannel] = useState("");
  const [status, setStatus] = useState("");
  const [minCharge, setMinCharge] = useState("");
  const [from, setFrom] = useState("");
  const [to, setTo] = useState("");
  const [cursor, setCursor] = useState<string | undefined>(undefined);
  const [active, setActive] = useState<Record<string, string | number | undefined>>({});

  const log = useRequestLog({ ...active, limit: 50, cursor });

  function submit(e: React.FormEvent) {
    e.preventDefault();
    setCursor(undefined);
    setActive({
      keyId: keyId || undefined,
      model: model || undefined,
      channel: channel || undefined,
      status: status || undefined,
      minCharge: minCharge ? Number(minCharge) : undefined,
      from: from ? new Date(from).toISOString() : undefined,
      to: to ? new Date(to).toISOString() : undefined,
    });
  }

  return (
    <Card title={t("requests.search.title")}>
      <form onSubmit={submit} className="flex flex-col gap-3">
        <p className="text-sm text-muted">{t("requests.search.intro")}</p>
        <div className="grid grid-cols-2 gap-3 sm:grid-cols-4">
          <Field label={t("requests.search.key")}>
            <TextInput value={keyId} onChange={(e) => setKeyId(e.target.value)} placeholder={t("requests.search.keyPlaceholder")} />
          </Field>
          <Field label={t("requests.search.model")}>
            <TextInput value={model} onChange={(e) => setModel(e.target.value)} placeholder="gpt-4o-mini" />
          </Field>
          <Field label={t("requests.search.channel")}>
            <TextInput value={channel} onChange={(e) => setChannel(e.target.value)} placeholder="openai-main" />
          </Field>
          <Field label={t("requests.search.status")}>
            <TextInput value={status} onChange={(e) => setStatus(e.target.value)} placeholder="settled" />
          </Field>
          <Field label={t("requests.search.from")}>
            <TextInput type="datetime-local" value={from} onChange={(e) => setFrom(e.target.value)} />
          </Field>
          <Field label={t("requests.search.to")}>
            <TextInput type="datetime-local" value={to} onChange={(e) => setTo(e.target.value)} />
          </Field>
          <Field label={t("requests.search.minCharge")} hint={t("requests.search.minChargeHint")}>
            <TextInput value={minCharge} onChange={(e) => setMinCharge(e.target.value)} placeholder="0" />
          </Field>
          <div className="flex items-end gap-2">
            <Button type="submit" isLoading={log.isFetching} loadingText={t("requests.search.searching")}>
              <Search className="h-4 w-4" /> {t("requests.search.search")}
            </Button>
          </div>
        </div>
      </form>
      {log.data ? (
        <div className="mt-4">
          <TableShell
            head={[
              { label: t("requests.search.colRequest"), truncate: true },
              t("requests.search.colAsked"),
              t("requests.search.colServed"),
              t("requests.search.colChannel"),
              t("requests.search.colStatus"),
              { label: t("requests.search.colTtft"), align: "right" },
              { label: t("requests.search.colTotal"), align: "right" },
              { label: t("requests.search.colTokens"), align: "right" },
              { label: t("requests.search.colCharged"), align: "right" },
              "",
            ]}
          >
            {log.data.rows.map((row) => (
              <tr key={row.requestId}>
                <Td mono truncate>
                  <button
                    type="button"
                    className="text-primary hover:underline"
                    onClick={() =>
                      onInspect({
                        requestId: row.requestId,
                        entryId: row.entryId,
                        model: row.modelRequested,
                        modelServed: row.modelServed,
                        channel: row.channel,
                        status: row.status,
                        ttftMs: row.ttftMs,
                        totalMs: row.totalMs,
                        inputTokens: row.inputTokens ?? 0,
                        outputTokens: row.outputTokens ?? 0,
                        cachedTokens: row.cachedTokens,
                        chargedMinor: row.chargeMinor ?? 0,
                        errorMessage: row.errorKind,
                      })
                    }
                  >
                    {row.requestId}
                  </button>
                </Td>
                <td>{row.modelRequested}</td>
                <td>{row.modelServed || "—"}</td>
                <td>{row.channel || "—"}</td>
                <td>
                  <StatusBadge status={row.status} />
                  {row.errorKind ? (
                    <p className="text-xs text-danger">{row.errorKind}</p>
                  ) : null}
                </td>
                <Td mono align="right">{row.ttftMs != null ? `${row.ttftMs}ms` : "—"}</Td>
                <Td mono align="right">{row.totalMs != null ? `${row.totalMs}ms` : "—"}</Td>
                <Td mono align="right">
                  {row.inputTokens}+{row.outputTokens}
                  {(row.cachedTokens ?? 0) > 0 ? ` (${row.cachedTokens} cached)` : ""}
                </Td>
                <Td mono align="right"><Cr minor={row.chargeMinor ?? 0} currency={display} /></Td>
                <td>
                  <button
                    type="button"
                    className="text-xs font-medium text-primary hover:underline"
                    onClick={() =>
                      onInspect({
                        requestId: row.requestId,
                        entryId: row.entryId,
                        model: row.modelRequested,
                        modelServed: row.modelServed,
                        channel: row.channel,
                        status: row.status,
                        ttftMs: row.ttftMs,
                        totalMs: row.totalMs,
                        inputTokens: row.inputTokens ?? 0,
                        outputTokens: row.outputTokens ?? 0,
                        cachedTokens: row.cachedTokens,
                        chargedMinor: row.chargeMinor ?? 0,
                        errorMessage: row.errorKind,
                      })
                    }
                  >
                    {t("requests.inspect")}
                  </button>
                </td>
              </tr>
            ))}
            {log.data.rows.length === 0 ? (
              <EmptyRows colSpan={10} icon={<Search />}>{t("requests.search.empty")}</EmptyRows>
            ) : null}
          </TableShell>
          {log.data.nextCursor != null ? (
            <p className="mt-2">
              <Button tone="ghost" onClick={() => setCursor(log.data?.nextCursor)}>{t("common.older")}</Button>
            </p>
          ) : null}
        </div>
      ) : null}
    </Card>
  );
}

/**
 * Customer Requests Log page: real-time in-flight turns + settled billing
 * records + slide-over detail drawer with collapsible offline verification.
 */
export function Requests() {
  const { t } = useTranslation();
  const [params, setParams] = useSearchParams();
  const [before, setBefore] = useState<number | undefined>(undefined);
  const [selectedRequest, setSelectedRequest] = useState<SelectedRequest | null>(null);
  const [proofOpen, setProofOpen] = useState(false);
  const [showLookup, setShowLookup] = useState(false);

  const records = useBillingRecords(100, before);
  const keys = useKeys();
  const display = useDisplay();
  const socket = useSharedBillingSocket();

  const keyFilter = params.get("key") ?? "";
  const modelFilter = params.get("model") ?? "";

  const prefixOf = useMemo(() => {
    const map = new Map<string, string>();
    for (const key of keys.data ?? []) {
      map.set(key.id.replaceAll("-", ""), key.prefix);
      map.set(key.id, key.prefix);
    }
    return map;
  }, [keys.data]);

  const rows = useMemo(
    () =>
      (records.data?.rows ?? []).filter((row) => {
        const prefix = row.keyId ? prefixOf.get(row.keyId) : undefined;
        if (keyFilter && prefix !== keyFilter) return false;
        if (modelFilter && row.model !== modelFilter) return false;
        return true;
      }),
    [records.data, keyFilter, modelFilter, prefixOf],
  );

  const stats = useMemo(() => {
    const today = new Date().toISOString().slice(0, 10);
    let todayTurns = 0;
    let todayTokens = 0;
    let todayCharged = 0;
    for (const row of records.data?.rows ?? []) {
      if (row.bookedOn === today) {
        todayTurns += 1;
        todayTokens += row.inputTokens + row.outputTokens;
        todayCharged += row.chargedMinor;
      }
    }
    const inFlight = socket.turns.filter((turn) => turn.state !== "settled").length;
    return { todayTurns, todayTokens, todayCharged, inFlight };
  }, [records.data, socket.turns]);

  function openInspector(req: SelectedRequest) {
    setProofOpen(false);
    setSelectedRequest(req);
  }

  return (
    <div className="flex flex-col gap-4">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h1 className="text-2xl font-bold">{t("requests.title")}</h1>
        <div className="flex flex-wrap items-center gap-3">
          <Button
            type="button"
            tone="ghost"
            className="min-h-8 px-2.5 py-1 text-xs"
            onClick={() => setShowLookup((v) => !v)}
          >
            <Search className="h-3.5 w-3.5" aria-hidden />
            {t("requests.lookupById")}
            <ChevronDown className={`h-3.5 w-3.5 transition-transform ${showLookup ? "rotate-180" : ""}`} />
          </Button>
          {socket.dead ? (
            <button
              type="button"
              onClick={socket.reconnect}
              title={t("requests.reconnect")}
              className="text-xs font-medium text-danger hover:text-ink"
            >
              {t("requests.connectionLost")}
            </button>
          ) : (
            <span className={`text-xs ${socket.live ? "text-success" : "text-muted"}`}>
              {socket.live ? t("requests.live") : t("requests.offline")}
            </span>
          )}
        </div>
      </div>

      {showLookup ? <ChargeReceiptLookup /> : null}
      <RequestSearch onInspect={openInspector} />

      <div className="flex flex-wrap gap-x-10 gap-y-4 rounded-xl border border-line bg-surface px-5 py-4 shadow-[0_1px_3px_rgba(20,34,64,.05)]">
        <StatChip
          label={t("requests.inFlight")}
          value={stats.inFlight}
          hint={stats.inFlight > 0 ? t("requests.turnsLive") : t("requests.none")}
        />
        <StatChip label={t("requests.turnsToday")} value={stats.todayTurns} />
        <StatChip
          label={t("requests.tokensToday")}
          value={stats.todayTokens.toLocaleString("en-US")}
          hint={t("requests.inOut")}
        />
        <StatChip
          label={t("requests.chargedToday")}
          value={<Cr minor={stats.todayCharged} currency={display} />}
        />
        <StatChip
          label={t("requests.avgTokens")}
          value={
            stats.todayTurns > 0 ? Math.round(stats.todayTokens / stats.todayTurns).toLocaleString("en-US") : "—"
          }
        />
      </div>

      <div className="flex flex-wrap gap-3">
        <TextInput
          placeholder={t("requests.keyPrefix")}
          value={keyFilter}
          onChange={(e) =>
            setParams((p) => {
              const next = new URLSearchParams(p);
              e.target.value ? next.set("key", e.target.value) : next.delete("key");
              return next;
            })
          }
        />
        <TextInput
          placeholder={t("requests.model")}
          value={modelFilter}
          onChange={(e) =>
            setParams((p) => {
              const next = new URLSearchParams(p);
              e.target.value ? next.set("model", e.target.value) : next.delete("model");
              return next;
            })
          }
        />
        {keyFilter || modelFilter ? (
          <Button tone="ghost" onClick={() => setParams({})}>
            {t("requests.clearFilters")}
          </Button>
        ) : null}
      </div>

      {socket.turns.length > 0 ? (
        <TableShell
          head={[{ label: t("requests.colRequest"), truncate: true }, t("common.model"), t("requests.state"), { label: t("requests.colLive"), align: "right" }]}
          sticky={false}
        >
          {socket.turns.map((turn) => (
            <tr key={turn.requestId}>
              <Td mono truncate>{turn.requestId}</Td>
              <td>{turn.model}</td>
              <td>
                <StatusBadge status={turn.state} />
              </td>
              <Td mono align="right">
                {turn.state === "settled" ? (
                  <>
                    <Cr minor={turn.chargedMinor ?? 0} currency={display} /> ·{" "}
                    <span title={settlementOutcome(turn.kind, t).detail}>
                      {settlementOutcome(turn.kind, t).label}
                    </span>
                  </>
                ) : turn.state === "streaming" ? (
                  t("requests.charsOut", { count: turn.outputChars ?? 0 })
                ) : (
                  <>
                    {t("requests.frozen")}{" "}<Cr minor={turn.freezeMinor ?? 0} currency={display} />
                  </>
                )}
              </Td>
            </tr>
          ))}
        </TableShell>
      ) : null}

      {records.isError ? (
        <PageState>{t("requests.readError")}</PageState>
      ) : (
        <>
          <TableShell
            head={[
              t("requests.colBooked"),
              { label: t("requests.colRequest"), truncate: true },
              t("common.model"),
              t("requests.colKey"),
              t("common.status"),
              { label: t("usage.in"), align: "right" },
              { label: t("usage.out"), align: "right" },
              { label: t("usage.charged"), align: "right" },
              "",
            ]}
            loading={records.isLoading ? 8 : 0}
          >
            {!records.isLoading &&
              rows.map((row) => {
                const keyLabel = row.keyId ? prefixOf.get(row.keyId) ?? row.keyId.slice(0, 8) : "—";
                const errorMessage = row.failureReason
                  ? row.failureReason
                  : row.failureReasonCommitment
                    ? t("requests.committedReason", { bytes: row.failureReasonCommitment.utf8Bytes })
                    : null;
                const inspectPayload: SelectedRequest = {
                  requestId: row.requestId,
                  entryId: row.entryId,
                  model: row.model,
                  status: row.status ?? "settled",
                  kind: row.kind,
                  bookedOn: row.bookedOn,
                  inputTokens: row.inputTokens,
                  outputTokens: row.outputTokens,
                  chargedMinor: row.chargedMinor,
                  keyLabel,
                  errorMessage,
                };
                return (
                  <tr key={row.requestId}>
                    <td>{row.bookedOn}</td>
                    <Td mono truncate>
                      <button
                        type="button"
                        className="text-primary hover:underline"
                        onClick={() => openInspector(inspectPayload)}
                      >
                        {row.requestId}
                      </button>
                    </Td>
                    <td>
                      <button
                        type="button"
                        className="text-primary hover:underline"
                        onClick={() =>
                          setParams((p) => {
                            const next = new URLSearchParams(p);
                            next.set("model", row.model);
                            return next;
                          })
                        }
                      >
                        {row.model}
                      </button>
                    </td>
                    <td className="mono">
                      {row.keyId ? (
                        <button
                          type="button"
                          className="text-primary hover:underline"
                          onClick={() =>
                            setParams((p) => {
                              const next = new URLSearchParams(p);
                              const prefix = prefixOf.get(row.keyId!) ?? row.keyId!;
                              next.set("key", prefix);
                              return next;
                            })
                          }
                        >
                          {keyLabel}
                        </button>
                      ) : (
                        "—"
                      )}
                    </td>
                    <td>
                      <StatusBadge status={row.status} />
                      <span
                        className="ml-1 text-xs text-muted"
                        title={settlementOutcome(row.kind, t).detail}
                      >
                        {settlementOutcome(row.kind, t).label}
                      </span>
                      {errorMessage ? <p className="text-xs text-danger">{errorMessage}</p> : null}
                    </td>
                    <Td mono align="right">{row.inputTokens}</Td>
                    <Td mono align="right">{row.outputTokens}</Td>
                    <Td mono align="right"><Cr minor={row.chargedMinor} currency={display} /></Td>
                    <td>
                      <button
                        type="button"
                        className="text-xs font-medium text-primary hover:underline"
                        onClick={() => openInspector(inspectPayload)}
                      >
                        {t("requests.inspect")}
                      </button>
                    </td>
                  </tr>
                );
              })}
            {!records.isLoading && rows.length === 0 ? (
              <EmptyRows colSpan={9} icon={<ArrowLeftRight />}>
                {keyFilter || modelFilter ? t("requests.emptyFiltered") : t("requests.empty")}
              </EmptyRows>
            ) : null}
          </TableShell>
          {records.data?.nextCursor != null ? (
            <p>
              <Button tone="ghost" onClick={() => setBefore(records.data?.nextCursor)}>
                {t("common.older")}
              </Button>
            </p>
          ) : null}
        </>
      )}

      {/* Slide-over detail drawer */}
      <Sheet
        open={selectedRequest !== null}
        onOpenChange={(open) => {
          if (!open) {
            setSelectedRequest(null);
            setProofOpen(false);
          }
        }}
      >
        <SheetContent side="right" className="w-full overflow-y-auto p-0 sm:max-w-xl">
          {selectedRequest ? (
            <div className="flex flex-col gap-5">
              <SheetHeader className="border-b border-line px-5 py-4 pr-12">
                <div className="flex flex-wrap items-center gap-2">
                  <SheetTitle className="text-base font-bold text-ink">
                    {selectedRequest.model}
                  </SheetTitle>
                  <StatusBadge status={selectedRequest.status} />
                  {selectedRequest.kind ? (
                    <Badge tone="secondary">
                      {settlementOutcome(selectedRequest.kind, t).label}
                    </Badge>
                  ) : null}
                </div>
                <SheetDescription className="flex items-center gap-1.5 text-xs">
                  <code className="mono break-all text-ink">{selectedRequest.requestId}</code>
                  <CopyButton value={selectedRequest.requestId} className="shrink-0" />
                </SheetDescription>
              </SheetHeader>

              <div className="flex flex-col gap-5 px-5 pb-6">
                {selectedRequest.errorMessage ? (
                  <Banner tone="error">{selectedRequest.errorMessage}</Banner>
                ) : null}

                {/* 2x2 summary grid */}
                <div className="grid grid-cols-2 gap-3">
                  <div className="rounded-lg border border-line bg-canvas/50 p-3">
                    <p className="text-[11px] font-medium uppercase tracking-wider text-muted">
                      {t("requests.drawer.charged")}
                    </p>
                    <p className="tnum mt-1 text-lg font-bold text-ink">
                      <Cr minor={selectedRequest.chargedMinor} currency={display} />
                    </p>
                  </div>
                  <div className="rounded-lg border border-line bg-canvas/50 p-3">
                    <p className="text-[11px] font-medium uppercase tracking-wider text-muted">
                      {t("common.tokens")}
                    </p>
                    <p className="mono tnum mt-1 text-sm font-semibold text-ink">
                      {selectedRequest.inputTokens.toLocaleString()} / {selectedRequest.outputTokens.toLocaleString()}
                    </p>
                    {selectedRequest.cachedTokens ? (
                      <p className="tnum text-[11px] text-muted">
                        {t("requests.drawer.cachedTokens", { count: selectedRequest.cachedTokens })}
                      </p>
                    ) : null}
                  </div>
                  <div className="rounded-lg border border-line bg-canvas/50 p-3">
                    <p className="text-[11px] font-medium uppercase tracking-wider text-muted">
                      {t("requests.drawer.latency")}
                    </p>
                    <p className="mono tnum mt-1 text-sm font-semibold text-ink">
                      {selectedRequest.ttftMs != null || selectedRequest.totalMs != null
                        ? `${selectedRequest.ttftMs ?? "—"} ms / ${selectedRequest.totalMs ?? "—"} ms`
                        : "—"}
                    </p>
                  </div>
                  <div className="rounded-lg border border-line bg-canvas/50 p-3">
                    <p className="text-[11px] font-medium uppercase tracking-wider text-muted">
                      {t("requests.drawer.context")}
                    </p>
                    <p className="mt-1 truncate text-xs font-medium text-ink">
                      {selectedRequest.channel ?? selectedRequest.keyLabel ?? "—"}
                    </p>
                    {selectedRequest.bookedOn ? (
                      <p className="tnum text-[11px] text-muted">{selectedRequest.bookedOn}</p>
                    ) : null}
                  </div>
                </div>

                {/* Collapsible Independent Proof & Receipt Accordion */}
                <details
                  open={proofOpen}
                  onToggle={(e) => setProofOpen((e.currentTarget as HTMLDetailsElement).open)}
                  className="rounded-xl border border-line bg-canvas/40 p-4"
                >
                  <summary className="flex cursor-pointer list-none items-center justify-between gap-2 text-sm font-semibold text-ink">
                    <span className="flex items-center gap-2">
                      <ShieldCheck className="h-4 w-4 text-primary" aria-hidden />
                      {t("requests.drawer.proofTitle")}
                    </span>
                    <ChevronDown
                      className={`h-4 w-4 text-muted transition-transform ${proofOpen ? "rotate-180" : ""}`}
                    />
                  </summary>
                  <div className="mt-4 flex flex-col gap-3 border-t border-line pt-4">
                    {selectedRequest.entryId ? (
                      <div className="flex items-center justify-between gap-2 text-xs">
                        <span className="text-muted">{t("requests.drawer.entryLabel")}:</span>
                        <a
                          href={`/verify?entry=${selectedRequest.entryId}`}
                          className="font-medium text-primary hover:underline"
                        >
                          {t("requests.drawer.verifyOffline")} →
                        </a>
                      </div>
                    ) : null}
                    {proofOpen ? (
                      <ChargeReceiptContent
                        identifier={selectedRequest.entryId || selectedRequest.requestId}
                      />
                    ) : null}
                  </div>
                </details>
              </div>
            </div>
          ) : null}
        </SheetContent>
      </Sheet>
    </div>
  );
}
