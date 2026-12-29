#!/usr/bin/env bash
set -euo pipefail
here=$(cd "$(dirname "$0")/.." && pwd)
name=lobbybox-e2e-$$
trap 'docker rm -f "$name" > /dev/null 2>&1 || true' EXIT
docker run -d --name "$name" --cpus 1 --memory 2g --memory-swap 2g --pids-limit 1000 -e CI=1 mcr.microsoft.com/playwright:v1.65.2-noble sleep 3600 > /dev/null
docker exec "$name" mkdir -p /app/target/release
if [ -z "${LOBBYBOX_LINUX_BIN:-}" ]; then
  echo "set LOBBYBOX_LINUX_BIN to a lobbybox binary built for Linux" >&2
  exit 2
fi
docker cp "$LOBBYBOX_LINUX_BIN" "$name:/app/target/release/lobbybox"
(cd "$here" && COPYFILE_DISABLE=1 tar --no-xattrs -cf - e2e example README.md 2> /dev/null || tar -cf - e2e example README.md) | docker cp - "$name:/app"
docker exec -w /app/e2e "$name" npm ci --no-audit --no-fund > /dev/null
docker exec -w /app/e2e "$name" npx playwright test
docker exec -w /app/e2e "$name" npx playwright test -c example.config.mjs
