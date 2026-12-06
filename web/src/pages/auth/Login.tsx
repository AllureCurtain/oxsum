import { useState, type FormEvent } from "react";
import { useTranslation } from "react-i18next";
import { Link, useNavigate, useSearchParams } from "react-router-dom";
import { useAuthMethods, useLogin, usePublicPricing, useTotpLogin } from "../../api/hooks";
import { Button, Field, TextInput } from "../../components/ui";
import { AuthCard, ErrorText } from "./shared";

export function Login() {
  const { t } = useTranslation();
  const login = useLogin();
  const totp = useTotpLogin();
  const methods = useAuthMethods();
  const publicPricing = usePublicPricing();
  const navigate = useNavigate();
  const [params] = useSearchParams();
  const offeredReturn = params.get("returnTo") ?? "";
  const returnTo = offeredReturn === "/application-link" || offeredReturn === "/setup" || offeredReturn.startsWith("/invite?token=") ? offeredReturn : "/";
  const [email, setEmail] = useState("");
  const [password, setPassword] = useState("");
  // When the first leg answers `requiresTotp`, the page swaps the password
  // form for a code field and carries the challenge forward — no session was
  // created, so nothing to invalidate on that arm.
  const [challengeToken, setChallengeToken] = useState<string | null>(null);
  const [code, setCode] = useState("");

  function submit(e: FormEvent) {
    e.preventDefault();
    login.mutate(
      { email, password },
      {
        onSuccess: (data) => {
          if ("requiresTotp" in data && data.requiresTotp) {
            setChallengeToken(data.challengeToken);
          } else {
            navigate(returnTo, { replace: true });
          }
        },
      },
    );
  }

  function submitTotp(e: FormEvent) {
    e.preventDefault();
    if (!challengeToken) return;
    totp.mutate(
      { challengeToken, code: code.trim() },
      { onSuccess: () => navigate(returnTo, { replace: true }) },
    );
  }

  if (challengeToken) {
    return (
      <AuthCard title={t("auth.twoFactor")}>
        <form onSubmit={submitTotp} className="flex flex-col gap-3">
          <p className="text-sm text-muted">{t("auth.twoFactorNote")}</p>
          <Field label={t("auth.authCode")}>
            <TextInput
              inputMode="numeric"
              autoComplete="one-time-code"
              required
              autoFocus
              value={code}
              onChange={(e) => setCode(e.target.value)}
              placeholder="123456"
            />
          </Field>
          <ErrorText error={totp.error} />
          <Button type="submit" disabled={totp.isPending}>
            {totp.isPending ? t("auth.verifying") : t("auth.verify")}
          </Button>
          <button
            type="button"
            className="text-sm text-primary"
            onClick={() => {
              setChallengeToken(null);
              setCode("");
              totp.reset();
            }}
          >
            {t("auth.backToSignIn")}
          </button>
        </form>
      </AuthCard>
    );
  }

  return (
    <AuthCard title={t("auth.signIn")}>
      <form onSubmit={submit} className="flex flex-col gap-3">
        <Field label={t("auth.email")}>
          <TextInput
            type="email"
            required
            autoComplete="email"
            value={email}
            onChange={(e) => setEmail(e.target.value)}
          />
        </Field>
        <Field label={t("auth.password")}>
          <TextInput
            type="password"
            required
            autoComplete="current-password"
            value={password}
            onChange={(e) => setPassword(e.target.value)}
          />
        </Field>
        <ErrorText error={login.error} />
        <Button type="submit" disabled={login.isPending}>
          {login.isPending ? t("auth.signingIn") : t("auth.signIn")}
        </Button>
      </form>
      {methods.data?.oauthGithub ? (
        <a
          href="/api/v1/auth/oauth/github"
          className="mt-3 block rounded-lg border border-line px-3 py-2 text-center text-sm hover:bg-canvas"
        >
          {t("auth.signInGithub")}
        </a>
      ) : null}
      {methods.data?.oidcProviders.map((name) => (
        <a
          key={name}
          href={`/api/v1/auth/oauth/${encodeURIComponent(name)}`}
          className="mt-3 block rounded-lg border border-line px-3 py-2 text-center text-sm hover:bg-canvas"
        >
          {t("auth.signInWith", { provider: name.replace(/^oidc:/, "") })}
        </a>
      ))}
      <p className="mt-4 flex justify-between text-sm">
        <Link to="/forgot-password" className="text-primary">
          {t("auth.forgotPassword")}
        </Link>
        <Link to="/register" className="text-primary">
          {t("auth.register")}
        </Link>
      </p>
      {publicPricing.data ? (
        <p className="mt-3 border-t border-line pt-3 text-center text-xs">
          <Link to="/catalog" className="text-muted hover:text-primary">
            {t("catalog.viewPricing")}
          </Link>
        </p>
      ) : null}
    </AuthCard>
  );
}
