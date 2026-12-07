#!/usr/bin/env bash
set -euo pipefail
umask 077
cd /opt/sydekyks-mvp
install -d -m 700 backups
stage=$(mktemp -d backups/.snapshot-XXXXXXXX)
trap 'rm -rf -- "$stage"' EXIT
docker compose --env-file production.env exec -T db pg_dump -Fc -U sydekyks_mvp -d sydekyks_mvp > "$stage/database.pgdump"
cp -a settings "$stage/"
cp production.env compose.yaml backup-recipient.txt "$stage/"
( cd "$stage" && sha256sum database.pgdump production.env compose.yaml settings/*.json > SHA256SUMS )
target="backups/mvp-$(date -u +%Y%m%dT%H%M%SZ).tar.gz.age"
tar -C "$stage" -czf - database.pgdump settings production.env compose.yaml backup-recipient.txt SHA256SUMS | age -r "$(cat backup-recipient.txt)" -o "$stage/encrypted.age.tmp"
mv "$stage/encrypted.age.tmp" "$target"
find backups -maxdepth 1 -type f -name 'mvp-*.tar.gz.age' -mtime +14 -delete
