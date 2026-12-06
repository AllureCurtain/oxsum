import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Coins, Download, RefreshCw } from "lucide-react";
import { useBusinessCryptoExceptions, useDisplay } from "../../api/hooks";
import {
  Badge,
  Banner,
  Button,
  Card,
  CopyButton,
  Cr,
  EmptyRows,
  NativeSelect,
  TableShell,
  Td,
} from "../../components/ui";
import { cn } from "../../lib/utils";

/**
 * Staff unified Solana + EVM crypto deposit exceptions & reconciliation panel
 * (`#business/crypto-ops`).
 */
export function BusinessCryptoOps() {
  const { t } = useTranslation();
  const display = useDisplay();
  const [rail, setRail] = useState<"" | "solana" | "crypto-evm">("");
  const [status, setStatus] = useState<"" | "underpaid" | "overpaid" | "late" | "flagged">("");

  const exceptions = useBusinessCryptoExceptions({
    rail: rail || undefined,
    status: status || undefined,
    limit: 100,
  });

  return (
    <div className="flex flex-col gap-6">
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div>
          <h2 className="text-xl font-bold">{t("biz.cryptoOps.title")}</h2>
          <p className="mt-0.5 text-sm text-muted">{t("biz.cryptoOps.intro")}</p>
        </div>
        <div className="flex flex-wrap items-center gap-2">
          <a
            href="/api/v1/business/crypto/reconciliation.csv"
            download="crypto-reconciliation.csv"
            className="inline-flex min-h-9 items-center gap-1.5 rounded-lg border border-line bg-surface px-3 py-1.5 text-xs font-medium text-ink transition-colors hover:bg-canvas"
          >
            <Download className="h-3.5 w-3.5" aria-hidden />
            {t("biz.cryptoOps.exportCsv")}
          </a>
          <Button
            type="button"
            tone="ghost"
            className="min-h-9 px-3 py-1.5 text-xs"
            onClick={() => void exceptions.refetch()}
            disabled={exceptions.isFetching}
          >
            <RefreshCw className={cn("h-3.5 w-3.5", exceptions.isFetching && "animate-spin")} />
            {t("common.refresh")}
          </Button>
        </div>
      </div>

      <Card
        title={t("biz.cryptoOps.exceptionsTitle")}
        actions={
          <div className="flex flex-wrap items-center gap-2">
            <NativeSelect
              aria-label={t("biz.cryptoOps.filterRail")}
              value={rail}
              onChange={(e) => setRail(e.target.value as typeof rail)}
              className="h-9 text-xs"
            >
              <option value="">{t("biz.cryptoOps.allRails")}</option>
              <option value="solana">Solana</option>
              <option value="crypto-evm">EVM</option>
            </NativeSelect>
            <NativeSelect
              aria-label={t("common.status")}
              value={status}
              onChange={(e) => setStatus(e.target.value as typeof status)}
              className="h-9 text-xs"
            >
              <option value="">{t("common.all")}</option>
              <option value="underpaid">{t("biz.cryptoOps.statuses.underpaid")}</option>
              <option value="overpaid">{t("biz.cryptoOps.statuses.overpaid")}</option>
              <option value="late">{t("biz.cryptoOps.statuses.late")}</option>
              <option value="flagged">{t("biz.cryptoOps.statuses.flagged")}</option>
            </NativeSelect>
          </div>
        }
      >
        {exceptions.isError ? (
          <Banner tone="error">{t("biz.loadError")}</Banner>
        ) : (
          <TableShell
            density="compact"
            sticky={false}
            loading={exceptions.isLoading ? 4 : 0}
            head={[
              t("biz.cryptoOps.colCustomer"),
              t("biz.integrations.colRail"),
              t("common.status"),
              { label: t("biz.cryptoOps.colExpected"), align: "right" },
              { label: t("biz.cryptoOps.colReceived"), align: "right" },
              t("biz.cryptoOps.colTxHash"),
              t("biz.cryptoOps.colUpdated"),
            ]}
          >
            {!exceptions.isLoading &&
              (exceptions.data ?? []).map((row) => (
                <tr key={row.depositId}>
                  <td>{row.organization}</td>
                  <td>
                    <Badge tone="secondary">{row.rail}</Badge>
                  </td>
                  <td>
                    <Badge tone={row.status === "flagged" ? "danger" : "warn"}>
                      {t(`biz.cryptoOps.statuses.${row.status}`, row.status)}
                    </Badge>
                  </td>
                  <Td mono align="right">
                    <Cr minor={row.amountMinor} currency={display} />
                  </Td>
                  <Td mono align="right">
                    {row.receivedMinor != null ? (
                      <Cr minor={row.receivedMinor} currency={display} />
                    ) : (
                      "—"
                    )}
                  </Td>
                  <td>
                    {row.txHash ? (
                      <div className="flex items-center gap-1">
                        <code className="mono max-w-28 truncate text-xs">{row.txHash}</code>
                        <CopyButton value={row.txHash} />
                      </div>
                    ) : (
                      "—"
                    )}
                  </td>
                  <Td>{row.updatedAt.slice(0, 16).replace("T", " ")}</Td>
                </tr>
              ))}
            {!exceptions.isLoading && (exceptions.data?.length ?? 0) === 0 ? (
              <EmptyRows colSpan={7} icon={<Coins />}>
                {t("biz.cryptoOps.empty")}
              </EmptyRows>
            ) : null}
          </TableShell>
        )}
      </Card>
    </div>
  );
}
