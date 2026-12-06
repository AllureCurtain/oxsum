#!/usr/bin/env bash
# Source-build quickstart: secrets remain in the private deployment env file.
set -euo pipefail
root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
command -v docker >/dev/null || { echo 'Docker is required.' >&2; exit 1; }
docker compose version >/dev/null
command -v python3 >/dev/null || { echo 'Python 3 is required for private secret generation.' >&2; exit 1; }
public_url=''
owner_email=''
while (($#)); do
    case "$1" in
        --public-url|--owner-email)
            (($# >= 2)) || { echo "$1 requires a value" >&2; exit 1; }
            if [[ $1 == --public-url ]]; then public_url=$2; else owner_email=$2; fi
            shift 2 ;;
        --help) echo 'Usage: scripts/quickstart.sh [--public-url https://wallet.example.com] [--owner-email owner@example.com]'; exit 0 ;;
        *) echo "Unknown argument: $1" >&2; exit 1 ;;
    esac
done
if [[ ! -f $root/deploy/.env && -z $owner_email ]]; then
    [[ -t 0 ]] || { echo '--owner-email is required for a fresh noninteractive deployment.' >&2; exit 1; }
    read -r -p 'Owner email: ' owner_email
fi
python3 "$root/scripts/quickstart-env.py" "$root/deploy" "$public_url" "$owner_email"
compose=(docker compose --env-file "$root/deploy/.env" -f "$root/deploy/docker-compose.quickstart.yml")
"${compose[@]}" up -d --build
for ((attempt=0; attempt<120; attempt++)); do
    if "${compose[@]}" exec -T oxsum curl -fsS -o /dev/null http://127.0.0.1:3000/readyz 2>/dev/null; then
        echo 'oxsum is ready. The setup invitation below expires 15 minutes after issuance.'
        # Print only the setup messages, never the full deployment logs or env.
        "${compose[@]}" logs --no-log-prefix oxsum | sed -n '/Owner setup link /p; /Use the invited email address/p'
        echo 'If the invitation has expired, run: docker compose --env-file deploy/.env -f deploy/docker-compose.quickstart.yml exec oxsum oxsum setup-link'
        exit 0
    fi
    sleep 2
done
echo 'Readiness timed out. Inspect docker compose ps and logs using deploy/docker-compose.quickstart.yml.' >&2
exit 1
