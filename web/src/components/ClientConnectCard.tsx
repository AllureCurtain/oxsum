import { useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { Check, Copy, Terminal } from "lucide-react";
import { Link } from "react-router-dom";
import { ApiError, useGatewayConnectInfo } from "../api/hooks";
import {
  Badge,
  Banner,
  Button,
  Card,
  CodeBlock,
  CopyButton,
  Select,
  Skeleton,
  Tabs,
  TabsContent,
  TabsList,
  TabsTrigger,
  copyToClipboard,
} from "./ui";
import { cn } from "../lib/utils";

interface ClientConnectCardProps {
  apiKey?: string | null;
  compact?: boolean;
}

function CopyableRow({ label, value }: { label: string; value: string }) {
  return (
    <div className="flex items-center justify-between gap-3 rounded-lg border border-line bg-canvas/60 px-3 py-2">
      <div className="min-w-0">
        <p className="text-[11px] font-medium uppercase tracking-wider text-muted">{label}</p>
        <p className="mono mt-0.5 truncate text-xs text-ink">{value}</p>
      </div>
      <CopyButton value={value} className="shrink-0" />
    </div>
  );
}

function CopySnippetButton({ code }: { code: string }) {
  const { t } = useTranslation();
  const [copied, setCopied] = useState(false);

  return (
    <Button
      type="button"
      tone="ghost"
      className="min-h-9 px-3 py-1.5 text-xs"
      onClick={async () => {
        if (await copyToClipboard(code)) {
          setCopied(true);
          setTimeout(() => setCopied(false), 1800);
        }
      }}
    >
      {copied ? <Check className="h-3.5 w-3.5 text-success" /> : <Copy className="h-3.5 w-3.5" />}
      {copied ? t("common.copied") : t("connect.copySnippet")}
    </Button>
  );
}

function LangToggle<T extends string>({
  options,
  value,
  onChange,
}: {
  options: readonly { value: T; label: string }[];
  value: T;
  onChange: (next: T) => void;
}) {
  return (
    <div className="inline-flex rounded-lg border border-line bg-canvas p-0.5">
      {options.map((opt) => {
        const active = opt.value === value;
        return (
          <button
            key={opt.value}
            type="button"
            aria-pressed={active}
            onClick={() => onChange(opt.value)}
            className={cn(
              "min-h-8 rounded-md px-2.5 py-1 text-xs font-medium transition-colors",
              active ? "bg-surface text-ink shadow-xs" : "text-muted hover:text-ink",
            )}
          >
            {opt.label}
          </button>
        );
      })}
    </div>
  );
}

/**
 * One-click client integration widget showing pre-configured endpoint URLs,
 * model selection, and copyable setup snippets for popular AI clients and SDKs.
 */
export function ClientConnectCard({ apiKey, compact = false }: ClientConnectCardProps) {
  const { t } = useTranslation();
  const connect = useGatewayConnectInfo();
  const [selectedModelOverride, setSelectedModelOverride] = useState<string | null>(null);
  const [openaiLang, setOpenaiLang] = useState<"python" | "node">("python");
  const [anthropicLang, setAnthropicLang] = useState<"python" | "ts">("python");

  const fallbackOrigin =
    typeof window !== "undefined" ? window.location.origin : "http://localhost:3000";

  const openaiBaseUrl = connect.data?.gatewayUrls.openaiBaseUrl ?? `${fallbackOrigin}/v1`;
  const anthropicBaseUrl = connect.data?.gatewayUrls.anthropicBaseUrl ?? fallbackOrigin;
  const geminiBaseUrl = connect.data?.gatewayUrls.geminiBaseUrl ?? `${fallbackOrigin}/v1beta`;

  const models = connect.data?.models ?? [];
  const selectedModel =
    selectedModelOverride ??
    connect.data?.defaultModel ??
    models[0]?.model ??
    "gpt-4o-mini";

  const selectedModelInfo = useMemo(
    () => models.find((m) => m.model === selectedModel),
    [models, selectedModel],
  );

  const token = apiKey?.trim() || "YOUR_OXSUM_API_KEY";
  const hasRealKey = Boolean(apiKey?.trim());

  const claudeCodeSnippet = `export ANTHROPIC_BASE_URL="${anthropicBaseUrl}"\nexport ANTHROPIC_AUTH_TOKEN="${token}"\nexport ANTHROPIC_MODEL="${selectedModel}"\nclaude`;

  const openaiSnippet =
    openaiLang === "python"
      ? `from openai import OpenAI\n\nclient = OpenAI(\n    base_url="${openaiBaseUrl}",\n    api_key="${token}",\n)\n\nresponse = client.chat.completions.create(\n    model="${selectedModel}",\n    messages=[{"role": "user", "content": "Hello!"}],\n)\nprint(response.choices[0].message.content)`
      : `import OpenAI from "openai";\n\nconst client = new OpenAI({\n  baseURL: "${openaiBaseUrl}",\n  apiKey: "${token}",\n});\n\nconst response = await client.chat.completions.create({\n  model: "${selectedModel}",\n  messages: [{ role: "user", content: "Hello!" }],\n});\nconsole.log(response.choices[0].message.content);`;

  const anthropicSnippet =
    anthropicLang === "python"
      ? `from anthropic import Anthropic\n\nclient = Anthropic(\n    base_url="${anthropicBaseUrl}",\n    api_key="${token}",\n)\n\nmessage = client.messages.create(\n    model="${selectedModel}",\n    max_tokens=512,\n    messages=[{"role": "user", "content": "Hello!"}],\n)\nprint(message.content[0].text)`
      : `import Anthropic from "@anthropic-ai/sdk";\n\nconst client = new Anthropic({\n  baseURL: "${anthropicBaseUrl}",\n  apiKey: "${token}",\n});\n\nconst message = await client.messages.create({\n  model: "${selectedModel}",\n  max_tokens: 512,\n  messages: [{ role: "user", content: "Hello!" }],\n});\nconsole.log(message.content);`;

  const isAnthropicOnly =
    selectedModelInfo != null &&
    selectedModelInfo.protocols.length === 1 &&
    selectedModelInfo.protocols[0] === "anthropic";

  const curlSnippet = isAnthropicOnly
    ? `curl ${anthropicBaseUrl}/v1/messages \\\n  -H "x-api-key: ${token}" \\\n  -H "anthropic-version: 2023-06-01" \\\n  -H "content-type: application/json" \\\n  -d '{\n    "model": "${selectedModel}",\n    "max_tokens": 256,\n    "messages": [{"role": "user", "content": "Hello!"}]\n  }'`
    : `curl ${openaiBaseUrl}/chat/completions \\\n  -H "Authorization: Bearer ${token}" \\\n  -H "Content-Type: application/json" \\\n  -d '{\n    "model": "${selectedModel}",\n    "messages": [{"role": "user", "content": "Hello!"}]\n  }'`;

  const showFallbackWarning =
    connect.error instanceof ApiError && connect.error.status !== 401;

  const body = (
    <div className="flex flex-col gap-4">
      {showFallbackWarning ? (
        <Banner tone="warn">{t("connect.loadFallback")}</Banner>
      ) : null}

      {connect.isLoading ? (
        <div className="flex flex-col gap-3">
          <Skeleton className="h-10 w-full" />
          <Skeleton className="h-28 w-full" />
        </div>
      ) : (
        <>
          {/* Endpoint URLs + model selector */}
          <div className="grid grid-cols-1 gap-2.5 lg:grid-cols-3">
            <CopyableRow label={t("connect.openaiBaseUrl")} value={openaiBaseUrl} />
            <CopyableRow label={t("connect.anthropicBaseUrl")} value={anthropicBaseUrl} />
            <div className="flex flex-col justify-center rounded-lg border border-line bg-canvas/60 px-3 py-1.5">
              <label
                htmlFor={compact ? "connect-model-compact" : "connect-model-overview"}
                className="text-[11px] font-medium uppercase tracking-wider text-muted"
              >
                {t("connect.modelLabel")}
              </label>
              {models.length > 0 ? (
                <Select
                  id={compact ? "connect-model-compact" : "connect-model-overview"}
                  value={selectedModel}
                  onChange={(e) => setSelectedModelOverride(e.target.value)}
                  className="mt-0.5 h-8 border-0 bg-transparent px-0 py-0 text-xs font-medium focus:ring-0"
                >
                  {models.map((m) => (
                    <option key={m.model} value={m.model}>
                      {m.model} ({m.billingMode})
                    </option>
                  ))}
                </Select>
              ) : (
                <p className="mono mt-0.5 text-xs text-muted">{selectedModel}</p>
              )}
            </div>
          </div>

          {!compact ? (
            <p className="text-xs text-muted">
              {t("connect.geminiEndpoint")}:{" "}
              <code className="mono text-ink">{geminiBaseUrl}</code>
            </p>
          ) : null}

          {!hasRealKey ? (
            <div className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-line bg-canvas px-3 py-2 text-xs text-muted">
              <span>{t("connect.placeholderHint")}</span>
              {!compact ? (
                <Link to="/keys" className="font-medium text-primary hover:underline">
                  {t("connect.createKeyLink")}
                </Link>
              ) : null}
            </div>
          ) : null}

          {/* 6 client tabs */}
          <Tabs defaultValue="claude-code">
            <TabsList
              variant="pill"
              aria-label={t("connect.clientsLabel")}
              className="w-full flex-nowrap overflow-x-auto sm:w-fit sm:flex-wrap"
            >
              <TabsTrigger value="claude-code" className="flex-none">
                {t("connect.tabClaudeCode")}
              </TabsTrigger>
              <TabsTrigger value="cursor" className="flex-none">
                {t("connect.tabCursor")}
              </TabsTrigger>
              <TabsTrigger value="cherry-studio" className="flex-none">
                {t("connect.tabCherryStudio")}
              </TabsTrigger>
              <TabsTrigger value="openai-sdk" className="flex-none">
                {t("connect.tabOpenaiSdk")}
              </TabsTrigger>
              <TabsTrigger value="anthropic-sdk" className="flex-none">
                {t("connect.tabAnthropicSdk")}
              </TabsTrigger>
              <TabsTrigger value="curl" className="flex-none">
                {t("connect.tabCurl")}
              </TabsTrigger>
            </TabsList>

            <TabsContent value="claude-code" className="mt-2 flex flex-col gap-2.5">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <p className="text-xs text-muted">{t("connect.claudeCodeNote")}</p>
                <CopySnippetButton code={claudeCodeSnippet} />
              </div>
              <CodeBlock code={claudeCodeSnippet} language="bash" />
            </TabsContent>

            <TabsContent value="cursor" className="mt-2 flex flex-col gap-2.5">
              <p className="text-xs text-muted">{t("connect.cursorNote")}</p>
              <div className="grid grid-cols-1 gap-2 sm:grid-cols-3">
                <CopyableRow label={t("connect.cursorBaseUrl")} value={openaiBaseUrl} />
                <CopyableRow label={t("connect.apiKeyLabel")} value={token} />
                <CopyableRow label={t("connect.modelIdLabel")} value={selectedModel} />
              </div>
            </TabsContent>

            <TabsContent value="cherry-studio" className="mt-2 flex flex-col gap-2.5">
              <p className="text-xs text-muted">{t("connect.cherryNote")}</p>
              <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
                <CopyableRow label={t("connect.cherryHost")} value={openaiBaseUrl} />
                <CopyableRow label={t("connect.apiKeyLabel")} value={token} />
                <CopyableRow label={t("connect.modelIdLabel")} value={selectedModel} />
                <CopyableRow label={t("connect.anthropicBaseUrl")} value={anthropicBaseUrl} />
              </div>
            </TabsContent>

            <TabsContent value="openai-sdk" className="mt-2 flex flex-col gap-2.5">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <LangToggle
                  value={openaiLang}
                  onChange={setOpenaiLang}
                  options={[
                    { value: "python", label: t("connect.langPython") },
                    { value: "node", label: t("connect.langNode") },
                  ]}
                />
                <CopySnippetButton code={openaiSnippet} />
              </div>
              <CodeBlock
                code={openaiSnippet}
                language={openaiLang === "python" ? "python" : "typescript"}
              />
            </TabsContent>

            <TabsContent value="anthropic-sdk" className="mt-2 flex flex-col gap-2.5">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <LangToggle
                  value={anthropicLang}
                  onChange={setAnthropicLang}
                  options={[
                    { value: "python", label: t("connect.langPython") },
                    { value: "ts", label: t("connect.langTypeScript") },
                  ]}
                />
                <CopySnippetButton code={anthropicSnippet} />
              </div>
              <CodeBlock
                code={anthropicSnippet}
                language={anthropicLang === "python" ? "python" : "typescript"}
              />
            </TabsContent>

            <TabsContent value="curl" className="mt-2 flex flex-col gap-2.5">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="flex items-center gap-2 text-xs text-muted">
                  <Terminal className="h-3.5 w-3.5" aria-hidden />
                  <span>{t("connect.curlNote")}</span>
                </div>
                <CopySnippetButton code={curlSnippet} />
              </div>
              <CodeBlock code={curlSnippet} language="bash" />
            </TabsContent>
          </Tabs>
        </>
      )}
    </div>
  );

  if (compact) {
    return body;
  }

  return (
    <Card
      title={t("connect.title")}
      actions={
        selectedModelInfo ? (
          <Badge variant="secondary">{selectedModelInfo.protocols.join(" / ")}</Badge>
        ) : undefined
      }
    >
      <p className="mb-3 text-xs text-muted">{t("connect.subtitle")}</p>
      {body}
    </Card>
  );
}
