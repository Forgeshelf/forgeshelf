#!/usr/bin/env bash
# Checks a running Forgeshelf stack through its web front: the SPA, the API
# behind Caddy, sign-in, and the published repositories.
set -euo pipefail
base="$1"
# Password of the first administrator (the compose smoke test sets this one).
password="${2:-smoke-admin}"

for _ in $(seq 1 90); do
  if curl -fsS "$base/health" >/dev/null 2>&1; then break; fi
  sleep 2
done
echo "health: $(curl -fsS "$base/health")"
curl -fsS "$base/" | grep -q '<div id="app"' && echo "front: ok"
curl -fsS "$base/sources" | grep -q '<div id="app"' && echo "front routes: ok"

code=$(curl -s -o /dev/null -w '%{http_code}' -X POST "$base/api/v1/auth/login" \
  -H 'Content-Type: application/json' -d "{\"username\":\"admin\",\"password\":\"$password\"}")
echo "sign-in: $code"
[ "$code" = 200 ]

# Published at startup, even empty.
for path in apt/dists/stable/InRelease rpm/stable/repodata/repomd.xml fdroid/repo/entry.jar; do
  for _ in $(seq 1 30); do
    code=$(curl -s -o /dev/null -w '%{http_code}' "$base/$path")
    [ "$code" = 200 ] && break
    sleep 2
  done
  echo "$path: $code"
  [ "$code" = 200 ]
done
address=$(curl -fsS "$base/fdroid/repo/index-v2.json" | grep -o '"address":"[^"]*"')
echo "F-Droid $address"
[ "$address" = "\"address\":\"$base/fdroid/repo\"" ]
echo "smoke test passed"
