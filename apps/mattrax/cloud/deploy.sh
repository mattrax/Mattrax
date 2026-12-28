#!/usr/bin/env bash
# Builds Mattrax and deploys it to production: the server binary over SSH with
# a ruse-restart handoff, then a CloudFront invalidation.
#
# Usage: deploy.sh [--skip-cloudfront]
#   --skip-cloudfront  skip the AWS access check and the CloudFront invalidation
set -euo pipefail

SKIP_CLOUDFRONT=0
for arg in "$@"; do
  case "${arg}" in
    --skip-cloudfront) SKIP_CLOUDFRONT=1 ;;
    *) printf 'error: unknown argument %s (usage: deploy.sh [--skip-cloudfront])\n' "${arg}" >&2; exit 2 ;;
  esac
done

HOST="${MATTRAX_DEPLOY_HOST:-ec2-user@mattrax2}"
PUBLIC_URL="${MATTRAX_PUBLIC_URL:-https://manage.mattrax.app}"
DISTRIBUTION_ID="${MATTRAX_CLOUDFRONT_DISTRIBUTION_ID:-ESAMVKL7TRRW2}"
TARGET="aarch64-unknown-linux-musl"
export AWS_PROFILE="${AWS_PROFILE:-mattrax}"
export AWS_REGION="${AWS_REGION:-us-east-1}"
export AWS_PAGER=""

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && git rev-parse --show-toplevel)"
CLOUD="${ROOT}/apps/mattrax/cloud"
SSH_OPTS=(-o BatchMode=yes -o ConnectTimeout=10)
cd "${ROOT}"

step() { printf '\n==> %s\n' "$*"; }
fail() { printf 'error: %s\n' "$*" >&2; exit 1; }

REV="$(git rev-parse --short=12 HEAD)"
if [ -n "$(git status --porcelain)" ]; then
  REV="${REV}-dirty"
fi
INSTANCE="${REV}-$(date -u +%Y%m%d%H%M%S)"

step "Checking tools"
TOOLS=(cargo cargo-zigbuild zig pnpm ssh scp curl)
if [ "${SKIP_CLOUDFRONT}" -eq 0 ]; then
  TOOLS+=(aws)
fi
for tool in "${TOOLS[@]}"; do
  command -v "${tool}" >/dev/null || fail "${tool} is not installed"
done
grep -qx "${TARGET}" <<<"$(rustup target list --installed)" || fail "rust target ${TARGET} is not installed (rustup target add ${TARGET})"

step "Checking SSH access to ${HOST}"
ssh "${SSH_OPTS[@]}" "${HOST}" '
  set -e
  sudo -n true
  id mattrax >/dev/null
  sudo -n test -f /etc/mattrax/mattrax.env
  sudo -n grep -q "^MATTRAX_PUBLIC_URL=." /etc/mattrax/mattrax.env
  sudo -n grep -q "^MATTRAX_SECRET_KEY=." /etc/mattrax/mattrax.env
  sudo -n grep -q "^MATTRAX_TENANT_CREATORS=." /etc/mattrax/mattrax.env
  command -v curl systemctl journalctl >/dev/null
  test "$(uname -m)" = aarch64
' || fail "SSH or sudo to ${HOST} failed (needs key-based SSH, passwordless sudo, the mattrax user and /etc/mattrax/mattrax.env with MATTRAX_PUBLIC_URL, MATTRAX_SECRET_KEY and MATTRAX_TENANT_CREATORS on aarch64)"

if [ "${SKIP_CLOUDFRONT}" -eq 0 ]; then
  step "Checking AWS access (profile ${AWS_PROFILE})"
  aws sts get-caller-identity --query Arn --output text || fail "AWS credentials are missing or expired (aws sso login --profile ${AWS_PROFILE}), or pass --skip-cloudfront"
  aws cloudfront get-distribution --id "${DISTRIBUTION_ID}" --query Distribution.Status --output text >/dev/null \
    || fail "cannot access CloudFront distribution ${DISTRIBUTION_ID}"
fi

step "Building web UI"
pnpm install --frozen-lockfile
pnpm --filter @mattrax/web build

step "Building ${TARGET} server"
cargo zigbuild --release --locked --target "${TARGET}" -p mattrax
BINARY="target/${TARGET}/release/mattrax"

step "Deploying ${INSTANCE} to ${HOST}"
REMOTE_DIR="$(ssh "${SSH_OPTS[@]}" "${HOST}" 'mktemp -d /tmp/mattrax-deploy.XXXXXX')"
scp -q "${SSH_OPTS[@]}" "${BINARY}" "${CLOUD}/mattrax@.service" "${CLOUD}/journald.conf" "${HOST}:${REMOTE_DIR}/"
ssh "${SSH_OPTS[@]}" "${HOST}" bash -s -- "${REMOTE_DIR}" "${INSTANCE}" <<'REMOTE'
set -euo pipefail
SRC="$1"
UNIT="mattrax@$2.service"
trap 'rm -rf "${SRC}"' EXIT

sha256sum "${SRC}/mattrax"
sudo -n install -o root -g root -m 0644 "${SRC}/mattrax@.service" /etc/systemd/system/mattrax@.service
sudo -n systemctl daemon-reload
if ! sudo -n cmp -s "${SRC}/journald.conf" /etc/systemd/journald.conf.d/mattrax.conf; then
  sudo -n install -D -o root -g root -m 0644 "${SRC}/journald.conf" /etc/systemd/journald.conf.d/mattrax.conf
  sudo -n systemctl restart systemd-journald
fi
sudo -n install -d -o mattrax -g mattrax -m 0700 /opt/mattrax/run
if sudo -n test -f /usr/local/bin/mattrax; then
  sudo -n cp -p /usr/local/bin/mattrax /usr/local/bin/mattrax.prev
fi
sudo -n install -o root -g root -m 0755 "${SRC}/mattrax" /usr/local/bin/mattrax

health() {
  curl -fsS --max-time 5 http://127.0.0.1:9005/api/v1/health >/dev/null
}

logs() {
  sudo -n systemctl status "$1" --no-pager >&2 || true
  sudo -n journalctl -u "$1" -n 50 --no-pager >&2 || true
}

if ! sudo -n find /opt/mattrax/run -mindepth 1 -name '*.sock' -print -quit | grep -q .; then
  echo "no running server to hand off from; restarting mattrax.service"
  sudo -n systemctl restart mattrax.service
  for _ in $(seq 1 30); do
    if health; then
      echo "mattrax.service is healthy"
      exit 0
    fi
    sleep 1
  done
  logs mattrax.service
  exit 1
fi

sudo -n systemctl start "${UNIT}"
for _ in $(seq 1 30); do
  if ! sudo -n systemctl is-active --quiet "${UNIT}"; then
    echo "${UNIT} exited before taking over" >&2
    logs "${UNIT}"
    exit 1
  fi
  running=$(sudo -n systemctl list-units 'mattrax*.service' --state=running --no-legend --plain | awk '{print $1}' | tr '\n' ' ')
  if [ "${running}" = "${UNIT} " ] && health; then
    echo "${UNIT} took over and is healthy"
    exit 0
  fi
  sleep 1
done

echo "timed out waiting for ${UNIT} to become the only running server" >&2
sudo -n systemctl list-units 'mattrax*.service' --state=running --no-pager >&2 || true
logs "${UNIT}"
sudo -n systemctl stop "${UNIT}" || true
exit 1
REMOTE

if [ "${SKIP_CLOUDFRONT}" -eq 0 ]; then
  step "Invalidating CloudFront ${DISTRIBUTION_ID}"
  aws cloudfront create-invalidation --distribution-id "${DISTRIBUTION_ID}" --paths '/*' \
    --query 'Invalidation.Id' --output text
else
  step "Skipping CloudFront invalidation; cached responses expire on their own"
fi

step "Checking ${PUBLIC_URL}"
curl -fsS --max-time 10 "${PUBLIC_URL}/api/v1/health"
printf '\n\nDeployed %s\n' "${INSTANCE}"