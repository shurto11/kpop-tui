#!/bin/sh
# kpop-web（DB の正を持つサーバー）と CLI 用の kpop-tui を、開発機から dynabook に入れ替える。
# ブラウザ版は kpop-web に埋め込まれているので一緒に更新される。
#
#   scripts/deploy.sh             送り先は dynabook
#   scripts/deploy.sh <host>      送り先を変える
#
# 初回は README の「サーバー（dynabook）」の手順で ~/kpop-tui に kpop.db・plays.db・config.toml を置いてから。
# 送ったあと応答を確かめ、応答しなければ前のバイナリに戻す。
set -eu

HOST="${1:-${DEPLOY_HOST:-dynabook}}"
ROOT=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)

echo "→ ビルド"
(cd "$ROOT" && cargo build --release --bins)

echo "→ $HOST へ送る"
sent=0
scp -q "$ROOT/target/release/kpop-web" "$HOST:kpop-tui/kpop-web.new" || sent=$?
if [ "$sent" = 255 ]; then
    echo "$HOST につなげませんでした（まず ssh $HOST で入れるか確かめてください）" >&2
    exit 1
elif [ "$sent" != 0 ]; then
    echo "$HOST の ~/kpop-tui へ送れませんでした。初回なら README の手順で ~/kpop-tui を作ってください" >&2
    exit 1
fi
scp -q "$ROOT/target/release/kpop-tui" "$HOST:kpop-tui/kpop-tui.new"
scp -q "$ROOT/scripts/backup-data.sh" "$HOST:kpop-tui/backup-data.sh"
ssh "$HOST" mkdir -p .config/systemd/user
scp -q "$ROOT/deploy/kpop-web.service" "$ROOT/deploy/kpop-backup.service" "$ROOT/deploy/kpop-backup.timer" \
    "$HOST:.config/systemd/user/"

ssh "$HOST" sh -s <<'REMOTE'
set -eu
cd "$HOME/kpop-tui"
if [ ! -f config.toml ]; then
    echo "~/kpop-tui/config.toml がありません（[web] token を書いたものを置いてください）" >&2
    exit 1
fi

# スキーマは新しい kpop-web の起動時に書き換わるので、その前に控えを取る
if [ -f kpop.db ]; then
    sqlite3 kpop.db ".backup kpop.db.prev"
    echo "  kpop.db を kpop.db.prev に控えた"
fi

# 動いているバイナリは mv でしか差し替えられない（cp だと Text file busy）
for bin in kpop-web kpop-tui; do
    if [ -f "$bin" ]; then cp -p "$bin" "$bin.prev"; fi
    chmod 755 "$bin.new"
    mv "$bin.new" "$bin"
done
chmod 755 backup-data.sh

systemctl --user daemon-reload
systemctl --user enable --quiet kpop-web.service kpop-backup.timer
systemctl --user start kpop-backup.timer
systemctl --user restart kpop-web.service

i=0
while [ "$i" -lt 20 ]; do
    i=$((i + 1))
    sleep 0.5
    systemctl --user is-active --quiet kpop-web.service || continue
    curl -fs -o /dev/null http://127.0.0.1:8788/ || continue
    echo "  127.0.0.1:8788 が応答した"
    exit 0
done

echo "新しい kpop-web が応答しません。前のものに戻します" >&2
systemctl --user status kpop-web.service --no-pager --lines 20 >&2 || true
if [ -f kpop-web.prev ]; then
    mv kpop-web.prev kpop-web
    systemctl --user restart kpop-web.service || true
    echo "戻しました" >&2
fi
exit 1
REMOTE

echo "✓ $HOST の kpop-web を入れ替えました"
echo "  手で戻すなら: ssh $HOST 'mv ~/kpop-tui/kpop-web.prev ~/kpop-tui/kpop-web && systemctl --user restart kpop-web'"
