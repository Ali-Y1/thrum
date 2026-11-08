#!/bin/sh
# Nightly backup: a pg_dump of the board and a tar of its home directory (the uploaded files),
# kept 14 days under /var/backups/thrum and copied to S3 when THRUM_BACKUP_S3 is set in .env.
# Both go through the compose services, so a host that kept its cairn volumes (README.md)
# needs nothing else.
# Cron: 15 3 * * * /opt/thrum/backup.sh >> /var/log/thrum-backup.log 2>&1
set -eu
cd "$(dirname "$0")"
S3=$(sed -n 's/^THRUM_BACKUP_S3=//p' .env)
DB=$(sed -n 's/^THRUM_DB=//p' .env)
DB=${DB:-thrum}
OUT=/var/backups/thrum
TS=$(date -u +%Y%m%dT%H%M%SZ)
mkdir -p "$OUT"

docker compose exec -T postgres pg_dump -U "$DB" -d "$DB" -Fc > "$OUT/thrum-$TS.dump.part"
mv "$OUT/thrum-$TS.dump.part" "$OUT/thrum-$TS.dump"

docker compose exec -T thrum tar czf - -C /var/lib/thrum . > "$OUT/files-$TS.tgz.part"
mv "$OUT/files-$TS.tgz.part" "$OUT/files-$TS.tgz"

if [ -n "$S3" ]; then
    aws s3 cp --only-show-errors "$OUT/thrum-$TS.dump" "$S3/thrum-$TS.dump"
    aws s3 cp --only-show-errors "$OUT/files-$TS.tgz" "$S3/files-$TS.tgz"
fi

find "$OUT" -type f -mtime +14 -delete
echo "$TS ok"
