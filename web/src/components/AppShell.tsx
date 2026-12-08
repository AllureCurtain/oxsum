import { NavLink, Outlet, useLocation, useNavigate } from "react-router-dom";
import type { LucideIcon } from "lucide-react";
import {
  ChartColumn,
  ChevronRight,
  KeyRound,
  Landmark,
  LayoutDashboard,
  LogOut,
  Menu,
  MessageSquare,
  Settings,
  ShieldCheck,
  Users,
  Wallet,
  Webhook,
  X,
} from "lucide-react";
import {
  useBranding,
  useCreateOrganization,
  useLogout,
  useOrganizations,
  usePublicPricing,
  useSession,
  useSessionContext,
  useSwitchOrganization,
  useSwitchContext,
} from "../api/hooks";
import { ApiError } from "../api/client";
import { BusinessContact } from "./BusinessContact";
import { applyBranding } from "../lib/branding";
import { surfaceForContext } from "../lib/session-surface";
import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Banner, Button, IconButton, PageState, TextInput } from "./ui";
import { LanguageSwitcher } from "./LanguageSwitcher";
import { LiveIsland } from "./LiveIsland";
import { BillingSocketProvider } from "../api/ws";
import { CatalogView } from "../pages/Catalog";

// Nav labels are i18n keys under `nav.*`, resolved with `t()` at render so the
// rail follows the header's language switch. Consolidated into 6 core items +
// 3 workspace items; sibling routes sit inside SectionSubnav and matchPrefixes
// keeps the parent rail item highlighted.
const NAV_GROUPS: readonly {
  labelKey: string;
  items: readonly NavItem[];
}[] = [
  {
    labelKey: "nav.core",
    items: [
      { to: "/", labelKey: "nav.overview", end: true, Icon: LayoutDashboard },
      { to: "/chat", labelKey: "nav.playground", Icon: MessageSquare },
      { to: "/keys", labelKey: "nav.apiKeys", Icon: KeyRound },
      {
        to: "/topup",
        labelKey: "nav.billingTopup",
        Icon: Wallet,
        matchPrefixes: ["/topup", "/plans", "/orders"],
      },
      {
        to: "/usage",
        labelKey: "nav.usageRequests",
        Icon: ChartColumn,
        matchPrefixes: ["/usage", "/requests", "/bills", "/pricing"],
      },
      {
        to: "/statements",
        labelKey: "nav.statementsTrust",
        Icon: ShieldCheck,
        matchPrefixes: ["/statements", "/billing", "/reports", "/evidence", "/log"],
      },
    ],
  },
  {
    labelKey: "nav.workspace",
    items: [
      { to: "/members", labelKey: "nav.teamLimits", Icon: Users },
      { to: "/webhooks", labelKey: "nav.webhooks", Icon: Webhook },
      { to: "/settings", labelKey: "nav.settings", Icon: Settings },
    ],
  },
];

const ADMIN_ITEM = { to: "/admin", labelKey: "nav.admin", Icon: ShieldCheck } as const;
const BUSINESS_ITEM = { to: "/business", labelKey: "nav.business", Icon: Landmark } as const;

type NavItem = {
  to: string;
  labelKey: string;
  end?: boolean;
  Icon: LucideIcon;
  matchPrefixes?: readonly string[];
};

function matchesNavItem(pathname: string, item: NavItem, routerActive: boolean): boolean {
  if (routerActive) return true;
  if (!item.matchPrefixes) return false;
  const clean = pathname.replace(/^\/app(?=\/|$)/, "") || "/";
  return item.matchPrefixes.some((prefix) => clean === prefix || clean.startsWith(`${prefix}/`));
}

// One flat index the breadcrumb resolves against — keeps every top-level and
// consolidated sub-page route mapped so crumbs render accurately everywhere.
const NAV_INDEX: Record<string, { labelKey: string; parent?: string }> = {
  "/": { labelKey: "nav.overview" },
  "/chat": { labelKey: "nav.playground" },
  "/keys": { labelKey: "nav.apiKeys" },
  "/topup": { labelKey: "nav.topup" },
  "/plans": { labelKey: "nav.plans" },
  "/orders": { labelKey: "nav.orders" },
  "/orders/new": { labelKey: "nav.orderNew", parent: "/orders" },
  "/orders/:id": { labelKey: "nav.order", parent: "/orders" },
  "/usage": { labelKey: "nav.usage" },
  "/requests": { labelKey: "nav.requests" },
  "/bills": { labelKey: "nav.bills" },
  "/pricing": { labelKey: "nav.pricing" },
  "/statements": { labelKey: "nav.statements" },
  "/statements/:id": { labelKey: "nav.statement", parent: "/statements" },
  "/billing": { labelKey: "nav.billing" },
  "/billing/:id": { labelKey: "nav.billingStatement", parent: "/billing" },
  "/reports": { labelKey: "nav.reports" },
  "/evidence": { labelKey: "nav.evidence" },
  "/log": { labelKey: "nav.log" },
  "/members": { labelKey: "nav.teamLimits" },
  "/webhooks": { labelKey: "nav.webhooks" },
  "/settings": { labelKey: "nav.settings" },
  "/device": { labelKey: "nav.device" },
  "/getting-started": { labelKey: "nav.gettingStarted" },
  "/admin": { labelKey: "nav.admin" },
  "/business": { labelKey: "nav.business" },
};

/** Pathname (+hash) → breadcrumb trail, e.g. /statements/s_123 → [Statements, s_123]. */
function breadcrumb(
  pathname: string,
  hash: string,
  t: (key: string) => string,
): { label: string; to?: string }[] {
  const path = pathname.replace(/^\/app\/?/, "/") || "/";
  const segments = path.split("/").filter(Boolean);

  // The Admin console addresses its sections through the hash
  // (#admin/<section>); the hash segment becomes the leaf crumb.
  const adminSection = /^#?admin\/([a-z-]+)$/.exec(hash)?.[1];
  if (path === "/admin" && adminSection) {
    return [{ label: t("nav.admin"), to: "/admin" }, { label: adminSection }];
  }

  if (segments.length > 1) {
    // Depth ≥2: link the parent list page, show the id segment verbatim.
    const parent = `/${segments[0]}`;
    const crumbs: { label: string; to?: string }[] = [];
    if (NAV_INDEX[parent]) {
      crumbs.push({ label: t(NAV_INDEX[parent].labelKey), to: parent });
    }
    crumbs.push({ label: segments.slice(1).join("/") });
    return crumbs;
  }
  const entry = NAV_INDEX[path];
  if (!entry) return [];
  if (entry.parent && NAV_INDEX[entry.parent]) {
    return [
      { label: t(NAV_INDEX[entry.parent].labelKey), to: entry.parent },
      { label: t(entry.labelKey) },
    ];
  }
  return [{ label: t(entry.labelKey) }];
}

function OrgSwitcher() {
  const { t } = useTranslation();
  const orgs = useOrganizations();
  const switchOrg = useSwitchOrganization();
  const create = useCreateOrganization();
  const session = useSession();
  const [open, setOpen] = useState(false);
  const [name, setName] = useState("");

  const current = session.data?.organization.id;
  return (
    <div className="relative">
      <button
        type="button"
        className="min-h-11 rounded-lg border border-line bg-surface px-2.5 py-1.5 text-left text-xs hover:bg-canvas sm:min-h-0"
        onClick={() => setOpen((v) => !v)}
      >
        {session.data?.organization.name ?? "…"} ▾
      </button>
      {open ? (
        <div className="absolute right-0 z-10 mt-1 w-64 rounded-lg border border-line bg-surface p-3 shadow-sm">
          <ul className="flex flex-col gap-1">
            {(orgs.data ?? []).map((entry) => (
              <li key={entry.organization.id}>
                <button
                  type="button"
                  className={`min-h-11 w-full rounded-md px-2.5 py-1.5 text-left text-sm hover:bg-canvas sm:min-h-0 ${
                    entry.organization.id === current ? "font-semibold text-primary" : ""
                  }`}
                  onClick={() => {
                    switchOrg.mutate(entry.organization.id);
                    setOpen(false);
                  }}
                >
                  {entry.organization.name}{" "}
                  <span className="text-xs text-muted">({entry.role})</span>
                </button>
              </li>
            ))}
          </ul>
          <form
            className="mt-2 flex gap-1.5 border-t border-line pt-2"
            onSubmit={(e) => {
              e.preventDefault();
              create.mutate(name, { onSuccess: () => setName("") });
            }}
          >
            <TextInput
              placeholder={t("nav.newTeamOrg")}
              value={name}
              onChange={(e) => setName(e.target.value)}
              required
            />
            <Button type="submit" tone="ghost" disabled={create.isPending}>
              {t("common.create")}
            </Button>
          </form>
        </div>
      ) : null}
    </div>
  );
}

function NavItems({ onNavigate }: { onNavigate?: () => void }) {
  const { t } = useTranslation();
  const { pathname } = useLocation();
  const navLinkClass = (active: boolean) =>
    `flex min-h-11 items-center gap-2.5 rounded-lg px-2.5 py-2 text-[13.5px] transition-colors ${
      active
        ? "bg-primary font-medium text-white"
        : "text-rail-ink hover:bg-rail-2 hover:text-rail-ink-active"
    }`;
  return (
    <>
      <div className="flex flex-1 flex-col gap-4">
        {NAV_GROUPS.map((group) => (
          <div key={group.labelKey}>
            <p className="mb-1 px-2.5 text-[11px] font-semibold uppercase tracking-wider text-rail-ink opacity-50">
              {t(group.labelKey)}
            </p>
            <div className="flex flex-col gap-0.5">
              {group.items.map((item) => {
                const { to, labelKey, Icon, end } = item;
                return (
                  <NavLink
                    key={to}
                    to={to}
                    end={end}
                    className={({ isActive }) => navLinkClass(matchesNavItem(pathname, item, isActive))}
                    onClick={onNavigate}
                  >
                    <Icon className="h-[18px] w-[18px] shrink-0" strokeWidth={1.75} />
                    {t(labelKey)}
                  </NavLink>
                );
              })}
            </div>
          </div>
        ))}
      </div>
      <BusinessNavItem navLink={({ isActive }) => navLinkClass(isActive)} onNavigate={onNavigate} t={t} />
      <div className="mt-4 border-t border-white/6 pt-3">
        <NavLink to={ADMIN_ITEM.to} className={({ isActive }) => navLinkClass(isActive)} onClick={onNavigate}>
          <ADMIN_ITEM.Icon className="h-[18px] w-[18px] shrink-0" strokeWidth={1.75} />
          {t(ADMIN_ITEM.labelKey)}
        </NavLink>
      </div>
    </>
  );
}

/** The staff-console rail entry — only a session carrying business staff
 * membership sees it (the context read's `business` is the membership marker);
 * the backend refuses every `/business/*` call for a non-staff session anyway. */
function BusinessNavItem({
  navLink,
  onNavigate,
  t,
}: {
  navLink: (s: { isActive: boolean }) => string;
  onNavigate?: () => void;
  t: (k: string) => string;
}) {
  const context = useSessionContext();
  if (context.data?.business == null) return null;
  return (
    <div className="mt-4 border-t border-white/6 pt-3">
      <NavLink to={BUSINESS_ITEM.to} className={navLink} onClick={onNavigate}>
        <BUSINESS_ITEM.Icon className="h-[18px] w-[18px] shrink-0" strokeWidth={1.75} />
        {t(BUSINESS_ITEM.labelKey)}
      </NavLink>
    </div>
  );
}

/** Authentication spans both authorities; /session is a customer-only read. */
export function AppShell() {
  const context = useSessionContext();
  const navigate = useNavigate();
  const location = useLocation();
  const { t } = useTranslation();
  const isUnauth = context.error instanceof ApiError && context.error.status === 401;
  const isRoot = location.pathname === "/" || location.pathname === "";
  const publicPricing = usePublicPricing(isUnauth && isRoot);
  const surface = context.data ? surfaceForContext(context.data) : undefined;

  useEffect(() => {
    if (isUnauth && !isRoot) {
      navigate("/login", { replace: true });
    } else if (isUnauth && isRoot && publicPricing.isError) {
      navigate("/login", { replace: true });
    } else if (surface === "business" && location.pathname !== "/business") {
      navigate("/business", { replace: true });
    }
  }, [isUnauth, isRoot, publicPricing.isError, surface, location.pathname, navigate]);

  if (isUnauth && isRoot) {
    if (publicPricing.data) return <CatalogView catalog={publicPricing.data} />;
    if (publicPricing.isLoading) return <p className="p-8 text-muted">{t("common.loading")}</p>;
    return null;
  }
  if (context.isError && !isUnauth) return <SessionReadError retry={() => void context.refetch()} busy={context.isFetching} />;
  if (!context.data) return <p className="p-8 text-muted">{t("common.loading")}</p>;
  if (surface === "revoked") return <RevokedShell email={context.data.user.email} />;
  return surface === "business" ? <BusinessShell /> : <CustomerShell />;
}

/** A denied or unavailable authority read must leave a usable way out. */
function SessionReadError({ retry, busy }: { retry: () => void; busy: boolean }) {
  const { t } = useTranslation();
  const logout = useLogout();
  const navigate = useNavigate();
  return <div className="mx-auto mt-24 flex max-w-sm flex-col gap-4 px-4">
    <LanguageSwitcher />
    <Banner tone="error">{t("auth.sessionReadError")}</Banner>
    <Button isLoading={busy} onClick={retry}>{t("common.retry")}</Button>
    <Button tone="ghost" isLoading={logout.isPending} onClick={() => logout.mutate(undefined, {
      onSettled: () => navigate("/login", { replace: true }),
    })}>{t("nav.logout")}</Button>
  </div>;
}

/**
 * The fully-revoked landing: `organizationId` and `business` are both null, so
 * the identity holds neither a customer membership nor a staff seat and no
 * surface can serve it. Routing it into `CustomerShell` would 401 on
 * `GET /session` and bounce `/` back to `/login` in a loop (issue #1072), so
 * it gets a terminal state with only the way out.
 */
function RevokedShell({ email }: { email: string }) {
  const { t } = useTranslation();
  const logout = useLogout();
  const navigate = useNavigate();
  const branding = useBranding();
  useEffect(() => applyBranding(branding.data), [branding.data]);
  return (
    <div className="flex min-h-screen flex-col items-center justify-center bg-canvas px-4">
      {branding.data?.name ? (
        <p className="mb-6 text-xl font-bold tracking-tight text-ink">{branding.data.name}</p>
      ) : null}
      <div className="w-full max-w-sm rounded-xl border border-line bg-surface p-8 text-center shadow-sm">
        <PageState icon={<ShieldCheck className="mx-auto h-8 w-8" strokeWidth={1.5} />}>
          <span className="font-medium text-ink">{t("auth.membershipRevoked")}</span>
        </PageState>
        <p className="mt-1 text-sm text-muted">{t("auth.membershipRevokedNote", { email })}</p>
        <Button
          className="mt-5 w-full"
          isLoading={logout.isPending}
          onClick={() =>
            logout.mutate(undefined, { onSettled: () => navigate("/login", { replace: true }) })
          }
        >
          {t("nav.logout")}
        </Button>
      </div>
    </div>
  );
}

function BusinessShell() {
  const { t } = useTranslation();
  const context = useSessionContext();
  const branding = useBranding();
  const switchContext = useSwitchContext();
  const logout = useLogout();
  const navigate = useNavigate();
  useEffect(() => applyBranding(branding.data), [branding.data]);
  return (
    <div className="min-h-screen">
      <header className="flex flex-wrap items-center justify-between gap-3 border-b border-line bg-surface px-4 py-3 sm:px-6">
        <p className="font-semibold">{branding.data?.name ?? "oxsum"}</p>
        <div className="flex flex-wrap items-center gap-3">
          <LanguageSwitcher />
          <span className="text-xs text-muted">{context.data?.user.email}</span>
          <Button tone="ghost" isLoading={switchContext.isPending} onClick={() =>
            switchContext.mutate("customer", { onSuccess: () => navigate("/", { replace: true }) })
          }>{t("biz.customerPortal")}</Button>
          <Button tone="ghost" onClick={() => logout.mutate(undefined, {
            onSettled: () => navigate("/login", { replace: true }),
          })}>{t("nav.logout")}</Button>
        </div>
      </header>
      <main className="px-4 py-4 sm:px-6 sm:py-6">
        {switchContext.error instanceof ApiError ? <Banner tone="error">{switchContext.error.message}</Banner> : null}
        <Outlet />
      </main>
      <BusinessContact />
    </div>
  );
}

function CustomerShell() {
  const { t } = useTranslation();
  const session = useSession();
  const logout = useLogout();
  const navigate = useNavigate();
  const location = useLocation();
  const [drawerOpen, setDrawerOpen] = useState(false);
  const branding = useBranding();

  // The seller's accent repaints the `primary` token family; a `null` accent
  // clears the override. Applied once per read — the token lives on `:root`,
  // so every page and component follows without a prop thread.
  useEffect(() => {
    applyBranding(branding.data);
  }, [branding.data]);

  // No session → the login page; `GET /session` answers 401 for an
  // unauthenticated caller, which useSession surfaces as an ApiError.
  useEffect(() => {
    if (session.error instanceof ApiError && session.error.status === 401) {
      navigate("/login", { replace: true });
    }
  }, [session.error, navigate]);

  // Route changes always close the drawer.
  useEffect(() => {
    setDrawerOpen(false);
  }, [location.pathname]);

  // Escape closes the drawer too.
  useEffect(() => {
    if (!drawerOpen) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") setDrawerOpen(false);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [drawerOpen]);

  if (session.isLoading) {
    return <p className="p-8 text-muted">{t("common.loading")}</p>;
  }
  if (!session.data) {
    return null;
  }
  const { user, role } = session.data;
  const crumbs = breadcrumb(location.pathname, location.hash, t);

  // One `/ws/billing` connection for the whole shell — the topbar island and
  // the requests page both subscribe to the provider rather than opening
  // their own sockets.
  return (
    <BillingSocketProvider>
    <div className="flex min-h-screen overflow-x-clip">
      {/* ---- mobile drawer (<640px) ---- */}
      {drawerOpen ? (
        <div className="fixed inset-0 z-40 sm:hidden">
          <div
            className="absolute inset-0 bg-ink/40"
            onClick={() => setDrawerOpen(false)}
            aria-hidden
          />
          <nav
            className="absolute inset-y-0 left-0 flex w-64 flex-col overflow-y-auto bg-rail px-3 py-5"
            aria-label={t("nav.mainNav")}
          >
            <div className="mb-5 flex items-center justify-between px-2.5">
              <p className="text-xl font-bold tracking-tight text-white">
                {branding.data?.logoUrl ? (
                  <img src={branding.data.logoUrl} alt={branding.data.name} className="h-7" />
                ) : (
                  (branding.data?.name ?? "oxsum")
                )}
              </p>
              <IconButton
                label={t("nav.closeNav")}
                className="border-transparent bg-transparent text-rail-ink hover:bg-rail-2 hover:text-white"
                onClick={() => setDrawerOpen(false)}
              >
                <X size={20} />
              </IconButton>
            </div>
            <NavItems />
          </nav>
        </div>
      ) : null}

      {/* ---- rail: 224px ≥1024px, icon strip 640–1024px, drawer below ---- */}
      <nav className="sticky top-0 hidden h-screen w-16 shrink-0 flex-col overflow-y-auto bg-rail px-3 py-5 sm:flex lg:w-56">
        <p className="mb-5 hidden px-2.5 text-xl font-bold tracking-tight text-white lg:block">
          {branding.data?.logoUrl ? (
            <img src={branding.data.logoUrl} alt={branding.data.name} className="h-7" />
          ) : (
            (branding.data?.name ?? "oxsum")
          )}
        </p>
        <p className="mb-5 px-2.5 text-xl font-bold tracking-tight text-white lg:hidden">
          {branding.data?.logoUrl ? (
            <img src={branding.data.logoUrl} alt={branding.data.name} className="h-7 w-7 object-contain" />
          ) : (
            (branding.data?.name ?? "ox").slice(0, 2)
          )}
        </p>
        <CollapsedNav />
        <ExpandedNav />
      </nav>

      {/* ---- main column ---- */}
      <div className="flex min-w-0 flex-1 flex-col">
        {/* the only sticky element on the page (mobile-floor M5) */}
        <div className="sticky top-0 z-30 flex h-[var(--topbar-h)] items-center justify-between border-b border-line bg-surface px-4 sm:px-6">
          <div className="flex min-w-0 items-center gap-2">
            <IconButton
              label={t("nav.openNav")}
              className="sm:hidden"
              onClick={() => setDrawerOpen(true)}
            >
              <Menu size={20} />
            </IconButton>
            <nav aria-label={t("nav.breadcrumb")} className="min-w-0">
              <ol className="flex items-center gap-1 text-sm">
                {crumbs.map((crumb, i) => (
                  <li key={i} className="flex min-w-0 items-center gap-1">
                    {i > 0 ? <ChevronRight className="h-3.5 w-3.5 shrink-0 text-muted" /> : null}
                    {crumb.to ? (
                      <NavLink
                        to={crumb.to}
                        className="truncate text-muted hover:text-ink"
                      >
                        {crumb.label}
                      </NavLink>
                    ) : (
                      <span
                        aria-current="page"
                        className={`truncate ${i === crumbs.length - 1 && i > 0 ? "mono text-xs" : "text-muted"}`}
                      >
                        {crumb.label}
                      </span>
                    )}
                  </li>
                ))}
              </ol>
            </nav>
          </div>
          <div className="flex shrink-0 items-center gap-2 sm:gap-3">
            <div className="hidden md:block">
              <LiveIsland />
            </div>
            <LanguageSwitcher />
            <OrgSwitcher />
            <span className="hidden text-xs text-muted xl:inline">
              {user.email} · {role}
            </span>
            <IconButton
              label={t("nav.logout")}
              className="sm:hidden"
              onClick={() =>
                logout.mutate(undefined, {
                  onSettled: () => navigate("/login", { replace: true }),
                })
              }
            >
              <LogOut size={18} />
            </IconButton>
            <button
              type="button"
              className="hidden rounded-lg border border-line bg-surface px-2.5 py-1.5 text-xs hover:bg-canvas sm:block"
              onClick={() =>
                logout.mutate(undefined, {
                  onSettled: () => navigate("/login", { replace: true }),
                })
              }
            >
              {t("nav.logout")}
            </button>
          </div>
        </div>

        {/* content */}
        <main className="flex-1 px-4 py-4 sm:px-6 sm:py-6">
          <Outlet />
        </main>
        <BusinessContact />
      </div>
    </div>
    </BillingSocketProvider>
  );
}

/** 640–1024px: icon-only strip, labels in the tooltip/title. */
function CollapsedNav() {
  const { t } = useTranslation();
  const { pathname } = useLocation();
  const navLinkClass = (active: boolean) =>
    `flex min-h-11 items-center justify-center rounded-lg p-2 transition-colors lg:hidden ${
      active
        ? "bg-primary text-white"
        : "text-rail-ink hover:bg-rail-2 hover:text-rail-ink-active"
    }`;
  return (
    <div className="flex flex-1 flex-col">
      {NAV_GROUPS.flatMap((g) => [...g.items]).map((item) => {
        const { to, labelKey, Icon, end } = item;
        return (
          <NavLink
            key={to}
            to={to}
            end={end}
            title={t(labelKey)}
            className={({ isActive }) => navLinkClass(matchesNavItem(pathname, item, isActive))}
          >
            <Icon className="h-[18px] w-[18px]" strokeWidth={1.75} />
            <span className="sr-only">{t(labelKey)}</span>
          </NavLink>
        );
      })}
      <BusinessCollapsed navLink={({ isActive }) => navLinkClass(isActive)} t={t} />
      <div className="mt-4 border-t border-white/6 pt-3">
        <NavLink
          to={ADMIN_ITEM.to}
          title={t(ADMIN_ITEM.labelKey)}
          className={({ isActive }) => navLinkClass(isActive)}
        >
          <ADMIN_ITEM.Icon className="h-[18px] w-[18px]" strokeWidth={1.75} />
          <span className="sr-only">{t(ADMIN_ITEM.labelKey)}</span>
        </NavLink>
      </div>
    </div>
  );
}

function BusinessCollapsed({
  navLink,
  t,
}: {
  navLink: (s: { isActive: boolean }) => string;
  t: (k: string) => string;
}) {
  const context = useSessionContext();
  if (context.data?.business == null) return null;
  return (
    <div className="mt-4 border-t border-white/6 pt-3">
      <NavLink to={BUSINESS_ITEM.to} title={t(BUSINESS_ITEM.labelKey)} className={navLink}>
        <BUSINESS_ITEM.Icon className="h-[18px] w-[18px]" strokeWidth={1.75} />
        <span className="sr-only">{t(BUSINESS_ITEM.labelKey)}</span>
      </NavLink>
    </div>
  );
}

/** ≥1024px: the full icon + label rail. */
function ExpandedNav() {
  return (
    <div className="hidden flex-1 flex-col lg:flex">
      <NavItems />
    </div>
  );
}
