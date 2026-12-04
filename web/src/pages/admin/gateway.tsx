import { useState } from "react";
import type { components } from "../../api/schema";
import { Banner, Button, Card, Field, NumberInput, Select, TableShell, Td } from "../../components/ui";
import { adminApi, useAdmin } from "./api";

type Health = components["schemas"]["GatewayHealth"];
type Policy = components["schemas"]["GatewayProtectionPolicy"];

export function GatewayOperations({ token, channels }: { token: string; channels: { name: string; models: { model: string }[] }[] }) {
  const health = useAdmin<Health>(token, "/gateway/health", [], true, () => 15000);
  const [channel, setChannel] = useState("");
  const [model, setModel] = useState("");
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const models = channels.find((c) => c.name === channel)?.models ?? [];
  return <Card title="Gateway health and connectivity">
    <p className="text-sm text-ink-secondary">Paid requests execute once. An isolated key or evicted channel affects subsequent requests. Probes measure model catalog latency; they do not generate paid inference.</p>
    <div className="mt-4 flex flex-wrap items-end gap-4">
      <Field label="Channel"><Select value={channel} onChange={(e) => { setChannel(e.target.value); setModel(""); }}><option value="">Choose channel</option>{channels.map((c) => <option key={c.name}>{c.name}</option>)}</Select></Field>
      <Field label="Model"><Select value={model} onChange={(e) => setModel(e.target.value)}><option value="">All configured models</option>{models.map((m) => <option key={m.model}>{m.model}</option>)}</Select></Field>
      <Button disabled={!channel || busy} isLoading={busy} onClick={async () => {
        setBusy(true); setError(null); setMessage(null);
        try { await adminApi(token, `/channels/${encodeURIComponent(channel)}/probe`, { method: "POST", body: model ? { model } : {} }); health.refresh(); setMessage("Probe observations refreshed. Observations within 30 seconds are reused."); }
        catch (e) { setError(e instanceof Error ? e.message : "Probe failed"); }
        finally { setBusy(false); }
      }}>Test connectivity and latency</Button>
      <Button tone="ghost" onClick={health.refresh}>Refresh health</Button>
    </div>
    {health.loading ? <p role="status">Loading gateway observations…</p> : null}
    {health.error || error ? <Banner tone="error">{error ?? health.error}</Banner> : null}
    {message ? <p role="status" className="mt-4 text-sm text-ink-secondary">{message}</p> : null}
    {health.data ? <>
      <p className="my-4 text-sm">Metrics: {health.data.metrics.state}. Active credential alerts: {health.data.alerts.length}.</p>
      {health.data.alerts.map((a) => <Banner key={a.credentialId} tone="error">{a.channel}: credential {a.credentialId.slice(0, 8)} isolated ({a.reason}). Replace or explicitly reactivate it in the credential pool after checking provider access.</Banner>)}
      <TableShell head={["Channel / model", "State", "Catalog HTTP", "Latency", "Observed"]}>
        {health.data.probes.map((p) => <tr key={`${p.credentialId}/${p.model}`}><Td>{p.channel} / {p.model}</Td><Td>{p.state}</Td><Td mono>{p.status ?? "Unavailable"}</Td><Td mono>{p.latencyMs} ms</Td><Td>{new Date(p.checkedAt).toLocaleString()}</Td></tr>)}
      </TableShell>
      {health.data.probes.length === 0 ? <p className="text-sm text-ink-secondary">No catalog observations yet.</p> : null}
      {Object.keys(health.data.metrics.samples).length > 0 ? <details className="my-4"><summary>Aggregated proxy counters</summary><dl>{Object.entries(health.data.metrics.samples).map(([name, value]) => <div key={name} className="flex justify-between gap-4"><dt>{name}</dt><dd className="font-mono">{value}</dd></div>)}</dl></details> : null}
      <ProtectionPolicy token={token} policy={health.data.policy} refresh={health.refresh} />
    </> : null}
  </Card>;
}
function ProtectionPolicy({ token, policy, refresh }: { token: string; policy: Policy; refresh: () => void }) {
  const [draft, setDraft] = useState<Policy | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const current = draft ?? policy;
  return <form className="mt-4 grid grid-cols-1 gap-4 sm:grid-cols-2" onSubmit={async (e) => {
    e.preventDefault(); setBusy(true); setError(null);
    try { await adminApi(token, "/gateway/policy", { method: "PUT", body: current }); setDraft(null); refresh(); }
    catch (e) { setError(e instanceof Error ? e.message : "Policy update failed"); }
    finally { setBusy(false); }
  }}>
    {([['consecutiveFailures', 'Failures before eviction'], ['evictionSeconds', 'Eviction seconds'], ['requestsPerMinute', 'Requests per minute (blank disables)'], ['tokensPerMinute', 'Tokens per minute (blank disables)']] as const).map(([key, label]) => <Field key={key} label={label}><NumberInput value={current[key] ?? ""} min={1} onChange={(e) => setDraft({ ...current, [key]: e.target.value === "" ? null : Number(e.target.value) })} /></Field>)}
    <Button type="submit" disabled={busy || !draft} isLoading={busy}>Save protection limits</Button>
    <p className="text-sm text-ink-secondary">Limits apply per proxy instance. Customer quota, balance, renewal and key budgets remain independent admission controls.</p>
    {error ? <Banner tone="error">{error}</Banner> : null}
  </form>;
}
