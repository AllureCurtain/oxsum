import { useTranslation } from "react-i18next";
import { ArrowRight, CheckCircle2, Circle, LockKeyhole } from "lucide-react";
import { useBusinessReadiness } from "../../api/hooks/readiness";
import { Badge, Banner, Button, Card, Progress, Skeleton } from "../../components/ui";

/** Guided 4+1 staff launch checklist showing live readiness state and direct section links. */
export function BusinessSetup() {
  const { t } = useTranslation();
  const query = useBusinessReadiness();
  const result = query.data;
  const done = result?.steps.filter((step) => step.state === "ready").length ?? 0;
  const total = result?.steps.length ?? 0;
  const percent = total > 0 ? Math.round((done / total) * 100) : 0;

  return (
    <div className="flex flex-col gap-6">
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div>
          <h2 className="text-xl font-bold">{t("businessReadiness.title")}</h2>
          <p className="mt-1 text-sm text-ink-secondary">{t("businessReadiness.intro")}</p>
        </div>
        {result?.ready ? (
          <a
            href="#business/overview"
            className="inline-flex min-h-9 items-center gap-1.5 rounded-lg bg-primary px-3.5 py-2 text-xs font-medium text-white shadow-[0_2px_8px_rgba(45,91,216,.28)] transition-colors hover:bg-primary-hover"
          >
            {t("businessReadiness.openOverview")}
            <ArrowRight className="h-3.5 w-3.5" aria-hidden />
          </a>
        ) : null}
      </div>

      <Card
        title={t("businessReadiness.checklist")}
        actions={
          <Button tone="ghost" disabled={query.isFetching} onClick={() => void query.refetch()}>
            {t("businessReadiness.refresh")}
          </Button>
        }
      >
        {query.isLoading ? (
          <div className="flex flex-col gap-3">
            <Skeleton className="h-5 w-56" />
            <Skeleton className="h-5 w-72" />
            <Skeleton className="h-5 w-64" />
          </div>
        ) : query.isError || !result ? (
          <Banner tone="error">{t("businessReadiness.error")}</Banner>
        ) : (
          <>
            <div className="mb-5 flex flex-col gap-2">
              <div className="flex items-center justify-between gap-2 text-sm" role="status">
                <span className="font-medium text-ink">
                  {t("businessReadiness.progress", { done, total })}
                </span>
                <Badge tone={result.ready ? "success" : "secondary"}>
                  {result.ready ? t("businessReadiness.readyBadge") : `${percent}%`}
                </Badge>
              </div>
              <Progress value={percent} className="w-full" />
            </div>

            <ol className="flex flex-col gap-3.5">
              {result.steps.map((step, index) => {
                const Icon =
                  step.state === "ready"
                    ? CheckCircle2
                    : step.state === "restricted"
                      ? LockKeyhole
                      : Circle;
                return (
                  <li
                    key={step.key}
                    className="flex items-start gap-3 rounded-lg border border-line bg-canvas/40 p-3.5"
                  >
                    <Icon
                      className={`mt-0.5 size-5 shrink-0 ${step.state === "ready" ? "text-success" : "text-muted"}`}
                      aria-hidden
                    />
                    <div className="min-w-0 flex-1">
                      <div className="flex flex-wrap items-center justify-between gap-2">
                        <h3 className="text-sm font-semibold text-ink">
                          {index + 1}. {t(`businessReadiness.steps.${step.key}.title`)}
                        </h3>
                        <Badge
                          tone={
                            step.state === "ready"
                              ? "success"
                              : step.state === "restricted"
                                ? "secondary"
                                : "warn"
                          }
                        >
                          {t(`businessReadiness.stepState.${step.state}`)}
                        </Badge>
                      </div>
                      <p className="mt-1 text-sm text-ink-secondary">
                        {step.state === "restricted"
                          ? t("businessReadiness.restricted")
                          : t(`businessReadiness.steps.${step.key}.${step.state}`)}
                      </p>
                      {step.action ? (
                        <p className="mt-2 flex flex-wrap gap-x-4 gap-y-1 text-sm">
                          <a
                            className="font-medium text-primary hover:underline"
                            href={`#business/${step.action}`}
                          >
                            {t(`businessReadiness.steps.${step.key}.action`)} →
                          </a>
                          {step.key === "collection" ? (
                            <a
                              className="font-medium text-primary hover:underline"
                              href="#business/collection"
                            >
                              {t("businessReadiness.collectionTerms")} →
                            </a>
                          ) : null}
                        </p>
                      ) : step.state !== "ready" ? (
                        <p className="mt-1 text-xs text-muted">{t("businessReadiness.askOwner")}</p>
                      ) : null}
                    </div>
                  </li>
                );
              })}
            </ol>
          </>
        )}
      </Card>

      <Card title={t("businessReadiness.boundaryTitle")}>
        <p className="text-sm text-ink-secondary">{t("businessReadiness.boundary")}</p>
        <p className="mt-2 text-sm text-ink-secondary">{t("businessReadiness.optional")}</p>
      </Card>
    </div>
  );
}
