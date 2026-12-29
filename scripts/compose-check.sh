#!/usr/bin/env bash
set -euo pipefail
binary=${1:?usage: compose-check.sh <static lobbybox binary for this Docker>}
here=$(cd "$(dirname "$0")/.." && pwd)
work=$(mktemp -d)
name=lobbybox-compose-$$
image=$name:local
cleanup() {
  docker compose -p "$name" -f "$work/compose.yaml" down --volumes > /dev/null 2>&1 || true
  docker rmi "$image" > /dev/null 2>&1 || true
  rm -rf "$work"
}
trap cleanup EXIT
platform=$(docker version --format '{{.Server.Os}}/{{.Server.Arch}}')
mkdir -p "$work/image/$platform"
cp "$binary" "$work/image/$platform/lobbybox"
chmod 755 "$work/image/$platform/lobbybox"
[ -f "$here/NOTICES" ] || make -C "$here" notices
cp "$here/LICENSE" "$here/NOTICES" "$work/image/$platform/"
cp "$here/Dockerfile" "$work/"
docker build --quiet --build-arg TARGETPLATFORM="$platform" -t "$image" "$work" > /dev/null
awk '/^```yaml$/ { inside = 1; next } /^```$/ { inside = 0 } inside' "$here/README.md" \
  | sed "s#ghcr.io/umpty/lobbybox:latest#$image#" > "$work/compose.yaml"
docker compose -p "$name" -f "$work/compose.yaml" up --detach
for _ in $(seq 1 60); do
  curl -fs http://127.0.0.1:7878/healthz > /dev/null && break
  sleep 1
done
python3 "$here/scripts/compose-check.py" || { docker compose -p "$name" -f "$work/compose.yaml" logs; exit 1; }
