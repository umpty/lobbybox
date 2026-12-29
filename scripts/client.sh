#!/usr/bin/env bash
set -euo pipefail
mode=${1:-build}
here=$(cd "$(dirname "$0")/.." && pwd)
name=lobbybox-client-$$
trap 'docker rm -f "$name" > /dev/null 2>&1 || true' EXIT
docker create --name "$name" --cpus 1 --memory 1g --pids-limit 200 node:24-bookworm sleep 600 > /dev/null
docker start "$name" > /dev/null
docker cp "$here/client" "$name:/w"
docker exec -w /w "$name" npm ci --no-audit --no-fund > /dev/null
docker exec -w /w "$name" npx tsc -p . 
docker exec -w /w "$name" npx tsc --noEmit --strict --lib ES2022,DOM lobby.d.ts usage.ts
if [ "$mode" = check ]; then
  docker cp "$name:/w/lobby.js" "$here/client/.lobby.built.js"
  if ! cmp -s "$here/client/lobby.js" "$here/client/.lobby.built.js"; then
    rm -f "$here/client/.lobby.built.js"
    echo "client/lobby.js is not what client/src/lobby.ts builds: run make client" >&2
    exit 1
  fi
  rm -f "$here/client/.lobby.built.js"
else
  docker cp "$name:/w/lobby.js" "$here/client/lobby.js"
fi
