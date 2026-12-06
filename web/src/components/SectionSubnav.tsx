import { useTranslation } from "react-i18next";
import { NavLink, Outlet } from "react-router-dom";
import { cn } from "../lib/utils";

export type CustomerSection = "billing" | "usage" | "trust";

interface SectionItem {
  to: string;
  labelKey: string;
  end?: boolean;
}

const SECTION_ITEMS: Record<CustomerSection, readonly SectionItem[]> = {
  billing: [
    { to: "/topup", labelKey: "nav.topupTab", end: true },
    { to: "/plans", labelKey: "nav.plansTab" },
    { to: "/orders", labelKey: "nav.ordersTab" },
  ],
  usage: [
    { to: "/usage", labelKey: "nav.usageTab", end: true },
    { to: "/requests", labelKey: "nav.requestsTab" },
    { to: "/bills", labelKey: "nav.billsTab" },
    { to: "/pricing", labelKey: "nav.pricingTab" },
  ],
  trust: [
    { to: "/statements", labelKey: "nav.statementsTab" },
    { to: "/billing", labelKey: "nav.billingTab" },
    { to: "/reports", labelKey: "nav.reportsTab" },
    { to: "/evidence", labelKey: "nav.evidenceTab" },
    { to: "/log", labelKey: "nav.logTab" },
  ],
};

/**
 * Semantic cross-page sub-navigation strip for consolidated customer sections
 * (`Billing & Top-up`, `Usage & Requests`, `Statements & Trust`).
 * Uses `<nav>` + `<NavLink>` rather than `role="tablist"` so route changes stay
 * semantic for assistive tech and all items stay on a single horizontally
 * scrollable row on mobile viewports.
 */
export function SectionSubnav({ section }: { section: CustomerSection }) {
  const { t } = useTranslation();
  const items = SECTION_ITEMS[section];

  return (
    <nav
      aria-label={t("nav.sectionNav")}
      className="mb-5 -mx-1 flex flex-nowrap items-center gap-1 overflow-x-auto border-b border-line px-1 pb-px"
    >
      {items.map((item) => (
        <NavLink
          key={item.to}
          to={item.to}
          end={item.end}
          className={({ isActive }) =>
            cn(
              "relative inline-flex min-h-10 flex-none items-center gap-1.5 whitespace-nowrap px-3 py-2 text-sm font-medium outline-none transition-colors duration-150",
              "focus-visible:rounded-md focus-visible:ring-2 focus-visible:ring-ring/30",
              isActive
                ? "text-ink after:absolute after:-bottom-px after:left-0 after:right-0 after:h-0.5 after:rounded-full after:bg-primary"
                : "text-muted hover:text-ink",
            )
          }
        >
          {t(item.labelKey)}
        </NavLink>
      ))}
    </nav>
  );
}

/** Route wrapper rendering `SectionSubnav` above the active section outlet. */
export function SectionLayout({ section }: { section: CustomerSection }) {
  return (
    <div className="flex min-w-0 flex-col">
      <SectionSubnav section={section} />
      <Outlet />
    </div>
  );
}
