# Self-hosted installation

The billing core is one binary plus PostgreSQL. The recommended source
quickstart adds Agentgateway for paid model traffic; see
[Source-build quickstart](#source-build-quickstart-and-initial-owner-link) below.
The numbered image-install procedure runs the billing core from a verified
image. This runbook takes a host to a serving oxsum deployment; the upgrade and restore
procedures have their own runbook (`docs/self-hosted-upgrade.md`), and the
development quick start stays in `docs/development.md` — this file is the
*deployment* path.

This Cala candidate requires a fresh database and separate migration/runtime
roles; it does not upgrade an existing financial history. Follow the
[Cala operations guide](cala-integration/operations.md) and complete the release
gates before deployment.

The numbered core-image procedure produces:

- `postgres` — PostgreSQL 17, the only stateful service (all of oxsum's state
  is database rows in shared `oxsum` and Cala `public` tables).
- `oxsum-migrate` — a one-shot container that runs `oxsum --migrate-only` and
  exits; the serving container refuses to start until it has.
- `oxsum` — the serving binary on `127.0.0.1:3000` by default.

## 0. Prerequisites

- Docker with the Compose plugin (`docker compose version`), v2.20 or later
  — the `service_completed_successfully` dependency condition needs it.
- A full checkout and Python 3 for the source-build quickstart. The verified
  core-image procedure needs only `deploy/`, this file and `scripts/`.
- 1 GB free memory for PostgreSQL's `/dev/shm` (the compose file sets it;
  restores build indexes in parallel and a smaller `/dev/shm` fails them).

## 1. Configure

```bash
cp deploy/operator.env.example deploy/.env
chmod 600 deploy/.env
$EDITOR deploy/.env
```

The minimum a boot needs:

```dotenv
OXSUM_IMAGE_REF=ghcr.io/allurecurtain/oxsum@sha256:<verified-registry-digest>
POSTGRES_PASSWORD=<openssl rand -hex 32>
OXSUM_RUNTIME_DATABASE_URL=postgres://oxsum_runtime:<separate-password>@postgres:5432/oxsum
OXSUM_ADMIN_TOKEN=<openssl rand -hex 32>
OXSUM_SECRET_KEY=<openssl rand -base64 32>
```

- `OXSUM_IMAGE_REF` — the immutable reference from the verified promotion
  receipt. Both migration and serving use exactly this image; no implicit
  `latest` is selected. Existing `OXSUM_IMAGE_TAG` deployments must replace that
  variable with the full reference before using this profile.
- `POSTGRES_PASSWORD` — the owner credential used by PostgreSQL and migration.
- `OXSUM_RUNTIME_DATABASE_URL` — the separate least-privilege serving login.
  Provision it and apply `scripts/accounting-runtime-role.sql` after migration.
- `OXSUM_ADMIN_TOKEN` — the operator token on `/api/v1/admin` and `/metrics`.
  The initialization calls below authenticate with it.
- `OXSUM_SECRET_KEY` — seals provider and rail credentials stored in the
  database. Required the moment a channel or payment rail exists — which the
  initialization below can create — and **losing it strands every sealed
  credential**. Back it up with the same care as the database.

Check the file before booting:

```bash
scripts/check-secrets.sh deploy/.env   # placeholders, permissions
scripts/check-config.sh  deploy/.env   # completeness, typos
```

`check-config` fails on any variable name no example documents — a typo'd
key is a silent misconfiguration — and warns if `OXSUM_DEMO_SEED` is on.
Demo data is opt-in (`OXSUM_DEMO_SEED=true`), only ever lands on an empty
database, and a deployment you mean to run must never set it.

### Where secrets live

`deploy/.env` is a Docker Compose env_file, plain `KEY=value` lines, mode
600, never committed (`deploy/.env` is gitignored). That is the supported
shape — every variable the server reads lands there.

Docker *secrets* (file-mounted under `/run/secrets`) are the stronger
alternative for a swarm or a secrets-managed host. The server reads
environment variables only; to use Docker secrets, translate them in the
compose service:

```yaml
    secrets: [oxsum_admin_token]
    entrypoint: >
      sh -c 'export OXSUM_ADMIN_TOKEN=$$(cat /run/secrets/oxsum_admin_token)
             && exec oxsum'
```

Either way: **never** commit a real value. `check-secrets.sh` catches the
placeholder values the examples ship, and refuses a world-readable file.

## 2. Boot the database

```bash
docker compose --env-file deploy/.env -f deploy/docker-compose.core.yml up -d postgres
docker compose --env-file deploy/.env -f deploy/docker-compose.core.yml ps
```

Wait for `postgres` to show `(healthy)` — `pg_isready` is its healthcheck.

## 3. Migrate the schema

```bash
docker compose --env-file deploy/.env -f deploy/docker-compose.core.yml run --rm oxsum-migrate
# expect: schema migrated to the latest migration included in this artifact
```

`oxsum --migrate-only` applies every pending migration and exits. It is
idempotent — running it again on a current schema is a no-op that still
prints the version. Serving validates readiness and never performs DDL.
Provision the runtime role and grants before starting the server. A failed migration refuses with the file named
and leaves the database at the last good version, never half-applied.

## 4. Start the server

```bash
docker compose --env-file deploy/.env -f deploy/docker-compose.core.yml up -d oxsum
docker compose --env-file deploy/.env -f deploy/docker-compose.core.yml ps
```

Expected:

```text
NAME                        STATUS
oxsum-core-postgres-1       Up (healthy)
oxsum-core-oxsum-1          Up (healthy)
```

`(healthy)` on `oxsum` is *readiness*, not liveness — the healthcheck polls
`GET /readyz`, which answers 200 only when the database answers and its
schema is current. Probe the endpoints yourself:

```bash
curl -s http://127.0.0.1:3000/healthz          # ok       — process up
curl -s http://127.0.0.1:3000/readyz           # ready with the schema required by this artifact
curl -s http://127.0.0.1:3000/api/v1/version   # {"data":{"version":...,"gitSha":...,"schemaVersion":...}}
```

`/api/v1/version` is the deployment's name-tag: the binary's package
version, the commit it was built from, and the schema level it migrates to.
Record it — the upgrade runbook reads the same endpoint to confirm a pull
landed the intended build.

## 5. Initialize the business

Everything until now is infrastructure; this step mints the deployment's
business and its owner through the T03 setup API. Merchant configuration is a
separate step; owner setup does not silently create a working payment route.

### 5.1 Mint a setup invitation (operator token)

```bash
curl -s -X POST http://127.0.0.1:3000/api/v1/admin/business/setup-tokens \
  -H "authorization: Bearer $OXSUM_ADMIN_TOKEN" \
  -H "content-type: application/json" \
  -d '{"idempotencyKey":"'"$(uuidgen || cat /proc/sys/kernel/random/uuid)"'",
       "ownerEmail":"owner@example.com"}'
```

```json
{"data":{"id":"…","businessId":"…","ownerEmail":"owner@example.com","token":"<setup-token>","expiresAt":"…"}}
```

The `token` is the invitation; it expires and it is shown once.

### 5.2 Accept ownership in the browser

Open `http://127.0.0.1:3000/app/setup`. Supply the setup token privately to the intended owner. The CLI may supply a private fragment link as documented below; never publish it or include it in a screenshot. The token is email-bound, expires after 30 minutes and can initialize the business only once.

A new owner enters the business name, invited email and a password of at least 12 characters, then explicitly accepts ownership. An existing user chooses **Already have an account? Sign in first**, completes the normal password/TOTP flow, and returns to setup to paste the token and accept as the displayed identity. Public signup never selects an owner.

After acceptance, sign in if necessary and select **Open business setup** to enter business context. Customer registration remains invitation-only. The form keeps its draft on an error; refreshing or leaving intentionally clears the token. If the response was lost, sign in with the intended account and reopen `/app/setup`: a current staff membership offers the console without repeating setup. If setup is still incomplete and the token expired, the deployer mints another token with a new idempotency key.

The API equivalents remain `POST /api/v1/business/setup/register` for a new identity and session-cookie `POST /api/v1/business/setup` for an existing user. The browser uses these same endpoints and their authority rules; see [API conventions](api.md#initial-business-owner-consent-629).
The owner logs into `http://127.0.0.1:3000/app` with that email and
password. Select Business context and open `/app/business`. The portal's
current editors and the Business APIs manage capabilities; browser setup and
onboarding extensions are tracked by #725. The legacy getting-started checklist
is not a complete readiness verdict. Never put the deployment token in a
customer browser. An existing identity signs in and accepts the setup token
through `POST /api/v1/business/setup` instead of registering again.

### 5.3 Optional: merchant payment rails

If `deploy/.env` completes a rail set (`OXSUM_STRIPE_*`,
`OXSUM_AIRWALLEX_*`, `OXSUM_HYPERSWITCH_*` or `OXSUM_X402_*`), boot with the
payment profile so the declaration is explicit:

```bash
docker compose --env-file deploy/.env -f deploy/docker-compose.core.yml \
               -f deploy/docker-compose.payment.yml up -d oxsum
```

Pair each rail's credentials with its merchant bootstrap:
`OXSUM_<RAIL>_MERCHANT_ACCOUNT_ID` and `OXSUM_<RAIL>_MERCHANT_MODE=test|live`.
`OXSUM_RAILS` (comma-separated) is the declared-intent check: name exactly
the rails you configured, and the boot refuses either direction of a
mismatch — a declared rail with no credentials, or credentials no
declaration names.

## 6. Verify

- `GET /api/v1/version` still answers; `gitSha` is the build you pulled.
- Log in as the owner, select Business context and verify the business identity
  and actual allowed actions. Verify the configured route and sale terms
  separately; a merchant row or reachable endpoint does not certify checkout.
- A first wallet request: register a customer organization
  (`POST /api/v1/auth/register`) once the business enables self-registration,
  or invite it from the owner session (`POST /api/v1/business/customer-invitations`).

## If boot refuses

The server names the variable in its refusal — the compose log carries the
exact line:

```bash
docker compose --env-file deploy/.env -f deploy/docker-compose.core.yml logs oxsum-migrate oxsum
```

- `OXSUM_* … are set together, or none` — a half-configured set (mailer,
  rail, OAuth). Complete the set or remove the part you set.
- `OXSUM_RAILS declares … but its OXSUM_… set is not complete` — the
  declared/intended mismatch above.
- `OXSUM_ADMIN_TOKEN must be at least 16 characters` — the placeholder is
  still in `deploy/.env`.
- `oxsum --check-config` inside the image runs the same parse without
  touching the database:

  ```bash
  docker compose --env-file deploy/.env -f deploy/docker-compose.core.yml run --rm --no-deps \
    oxsum --check-config
  ```

## Backup from day one

```bash
env -u DATABASE_URL CONTAINER=oxsum-core-postgres-1 POSTGRES_DB=oxsum \
  scripts/backup.sh /private/backups
```

produces a private dump and version-2 portable `.manifest.json` under the
selected output directory, recording snapshot schema/counts and SHA-256. Both files are
private and non-overwriting. Connection selection is explicit; `.env` is never
executed. See [backup/restore](operator-backup-restore.md) for local-URL mode and
the strict manifest contract. The dump contains live
secrets — encrypt at rest. `scripts/restore.sh` and
`docs/self-hosted-upgrade.md` cover the restore half.

## Source-build quickstart and initial owner link

From a fresh checkout, run:

```bash
scripts/quickstart.sh --owner-email owner@example.com --public-url https://wallet.example.com
```

Docker Compose and Python 3 are required. The script creates `deploy/.env` with
mode 0600 using operating-system randomness, runs
`deploy/docker-compose.quickstart.yml`, waits for readiness, and prints the
email-bound owner invitation. An existing private env file is reused without
rotating secrets. Omit `--public-url` for local `http://localhost:3000` use.
A cold source build downloads and compiles dependencies and may take much longer
than two minutes; cached images remove that build cost. This profile builds local
source with two compiler jobs and without LTO to bound memory on an 8 GiB
builder. It is not a release promotion or exact-image certification; normal
Dockerfile builds retain the release optimization defaults.

There are three persistent containers (PostgreSQL 17, oxsum, Agentgateway) and
two one-shot containers (migration/provisioning and the gateway binary/config
initializer). PostgreSQL has no host port and uses an internal network. oxsum
and Agentgateway share a network namespace so the financial processor, inner
LLM listener and metrics stay on loopback. Only 3000 and 18080 publish on host
loopback by default. Never expose 18081, 18095 or 18096.

The migrator runs `--migrate-only --provision-runtime-role` with the database
owner. It creates or refreshes `OXSUM_RUNTIME_DB_USER` (default `oxsum_runtime`)
using `OXSUM_RUNTIME_DB_PASSWORD`, then applies exactly the grants in
`scripts/accounting-runtime-role.sql`. Privileged existing roles, ownership,
memberships and ambient CREATE access are refused. Serving prefers
`OXSUM_RUNTIME_DATABASE_URL`; the Compose service clears the owner and runtime
provisioning passwords. Role provisioning is never accepted as a serving flag.

`OXSUM_OWNER_EMAIL` supplies deployment intent. With `OXSUM_AUTO_SETUP_LINK=true`
(the default), the first serving boot prints one invitation if the business is
uninitialized and has never had a setup invitation. Restarting or letting it
expire does not create another secret. To issue a fresh invitation explicitly:

```bash
docker compose --env-file deploy/.env -f deploy/docker-compose.quickstart.yml exec oxsum oxsum setup-link --email owner@example.com
```

CLI invitations expire in 15 minutes and can be accepted once. The token is in
`/app/setup#token=…`; the browser loads it into memory and removes the fragment
from the address bar. Fragments are not sent in HTTP requests or Referer headers.
The deployment's console/container logs contain the initial invitation and must
remain private. Disable automatic printing with `OXSUM_AUTO_SETUP_LINK=false`
when operator log readers must not see it, then invoke the CLI privately.
The administrator setup-token HTTP API retains its existing 30-minute lifetime.
Neither path grants ownership to the first public registrant.

Copy `deploy/Caddyfile.example` into your host Caddy configuration and replace
the hostname. Caddy obtains TLS certificates and routes `/v1/*` and `/v1beta/*`
to Agentgateway; all other paths go to oxsum. Set `OXSUM_PUBLIC_URL` to the HTTPS
origin and `OXSUM_SESSION_COOKIE_SECURE=true` before serving public traffic.

Standard Agentgateway builds fetch and SHA-256 verify the pinned v1.8.0 raw
release executable for amd64 or arm64. An offline build can override the download
stage with the directory produced by `scripts/agentgateway.py install --platform
linux-arm64` (or `linux-amd64`):

```bash
docker buildx build --load -t oxsum-agentgateway:v1.8.0 -f deploy/Dockerfile.agentgateway \
  --build-context agentgateway-binaries=/absolute/verified/tools .
```

The offline executable is checksum-verified again inside the runtime stage. Base
images and package layers must also be cached for a fully air-gapped build.

### Required outbound network policy

An internal database network does not filter the egress bridge. Before allowing
untrusted catalog URLs, enforce outbound destination policy on the **Docker
host** (inside the Linux VM when using Docker Desktop/Kiri), or an equivalent
cloud/container firewall. Block IPv4 private ranges `10.0.0.0/8`,
`172.16.0.0/12`, `192.168.0.0/16`, link-local `169.254.0.0/16`, loopback
`127.0.0.0/8`, and carrier-grade NAT `100.64.0.0/10` from `oxsum_egress`.
This includes cloud metadata services such as `169.254.169.254`. Keep public
DNS and HTTPS provider/payment traffic available. If IPv6 egress is enabled,
apply equivalent `ip6tables`/nftables rules for `fc00::/7`, `fe80::/10` and `::1/128`
and your provider's metadata destinations; IPv4 rules alone do not cover IPv6.

For a standard Linux Docker bridge, derive the actual bridge interface with
`docker network inspect oxsum-quickstart_oxsum_egress` (the default is `br-` plus
the first 12 characters of its network ID). Add a dedicated, persistent
`DOCKER-USER` chain jump scoped to `-i <egress-bridge>`; accept
`ESTABLISHED,RELATED` replies first, then reject those destination ranges.
For example, after substituting the observed bridge interface:

```bash
# Run on the Linux Docker host; integrate these rules into its persistent policy.
OXSUM_EGRESS_BRIDGE=br-REPLACE_WITH_NETWORK_ID_PREFIX
sudo iptables -N OXSUM_EGRESS
sudo iptables -A OXSUM_EGRESS -m conntrack --ctstate ESTABLISHED,RELATED -j RETURN
for cidr in 10.0.0.0/8 172.16.0.0/12 192.168.0.0/16 169.254.0.0/16 127.0.0.0/8 100.64.0.0/10; do
  sudo iptables -A OXSUM_EGRESS -d "$cidr" -j REJECT
done
sudo iptables -A OXSUM_EGRESS -j RETURN
sudo iptables -I DOCKER-USER 1 -i "$OXSUM_EGRESS_BRIDGE" -j OXSUM_EGRESS
sudo iptables -I INPUT 1 -i "$OXSUM_EGRESS_BRIDGE" -j OXSUM_EGRESS
```

The named chain must be new; on subsequent runs update the existing policy
instead of adding duplicate jumps. These rules cover both forwarded destinations
and host services reached through that bridge. Do not replace the host's firewall
or flush Docker's rules. The explicit PostgreSQL connection on `oxsum_internal`
is separate; restrict that bridge to the required PostgreSQL port if other
containers share it. Agentgateway and oxsum intentionally share loopback, so
network policy supplements their authenticated private financial hook.

Verify policy from an attached test container: public HTTPS succeeds while a
private-address HTTP listener and the metadata address fail. Repeat after Docker
or firewall restarts. Compose does not silently install host firewall rules.
