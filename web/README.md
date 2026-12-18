# kpop-web — ブラウザ版

`kpop.db` をスマホのブラウザから閲覧・検索できるようにしたもの。Tailscale 経由で tailnet 内にだけ公開する。
ブラウザからは閲覧だけ。

ふだんは dynabook で DB の正を持つサーバーとして動いている（`config.toml` に `[web] token` があるとき）。
そのときは kpop.db を読み書きで開き、TUI からの書き込みと写しの同期（`/api/sync/*`）も受け付ける。
置き方は [README の「サーバー（dynabook）」](../README.md#サーバーdynabook)。公開先は `https://kpop.yoshu.닷넷/`（tailnet 内だけ。`https://dynabook.tail03bd8e.ts.net:8788/` でも開ける）。

## 構成

```
src/lib.rs        db / models / scraper / spotify / tui を共有ライブラリ化
src/main.rs       bin: kpop-tui  (従来のTUI)
src/bin/web.rs    bin: kpop-web  (axum サーバー + JSON API)
web/index.html    フロントエンド（バイナリに include_str! で埋め込み）
web/app.css
web/app.js
scripts/kpop-web.sh  起動 + tailscale serve
```

`[web] token` が無いときは `Database::open_readonly()` で開くのでマイグレーションが走らず、
TUI版を起動したままでも書き込みが競合しない。plays.db も、あれば読み取り専用で開いて再生回数を出す
（無ければ再生回数が空になるだけ）。以下はこの読み取り専用で手元から動かす場合。

## 起動（手元の kpop.db を見るだけのとき）

```bash
# 初回のみ tailscale を sudo 無しで操作できるようにしておくと楽
sudo tailscale set --operator=$USER

./scripts/kpop-web.sh          # 既定 127.0.0.1:8787 + tailscale serve
./scripts/kpop-web.sh 9000     # ポート指定
./scripts/kpop-web.sh --stop   # tailnet への公開を解除
```

公開後は tailnet 内の端末（スマホなど）から:

```
https://ubuntubook.tail03bd8e.ts.net/
```

`tailscale serve` は tailnet 内限定で、インターネットには出ない
（出す場合は `tailscale funnel` だが個人データなので非推奨）。

サーバー単体で動かす場合:

```bash
cargo run --release --bin kpop-web -- --addr 127.0.0.1:8787
KPOP_WEB_ADDR=100.119.188.59:8787 cargo run --release --bin kpop-web
```

## 画面

| ルート | 内容 |
| --- | --- |
| `#/` | Today's Drops（TUIのMainMenuと同じ選曲ロジック）+ TrackData + Around-The-Day Drops + Credits |
| `#/search/writer` | Writer検索（前方一致サジェスト） |
| `#/search/track` | 曲検索（Artist → Track のサジェスト） |
| `#/writer/<name>` | Writer検索結果（WriterData（Instagram 付き）/ Statistics+Rank（`plays` 行付き）/ 年別グラフ / 曲リスト（Plays 列付き）） |
| `#/song/<artist>/<track>` | 曲検索結果（Home の内容 + Plays 枠） |
| `#/view/log` | 入力順（新しい順） |
| `#/view/credits` | CreditData（Artist順・日付順） |
| `#/view/tracks` `#/view/tracks/soty` `#/view/tracks/aoty` | TrackData（Plays 列付き。見出しを押すと並べ替え） |
| `#/view/artists` / `#/view/writers` | ArtistData / WriterData |
| `#/ranking/writer/<songs\|plays>/<role>` | Ranking > Writer（role は `all` / `lyricist` / `composer` / `arranger` / `writer`）。`#/ranking` は前回の並べ方で開く |

各Viewには絞り込み入力があり、9,000件超のCreditDataもスクロールに応じて
120行ずつ追加描画する。Artist/Track/Name のセルはリンクになっていて相互に辿れる。

TUI に合わせているところ:

- **Plays 枠**（曲検索）: 年ごとの再生回数を横棒、月ごとを縦棒（最初に再生した月から今月まで）で出し、
  多い月3つは棒の下に回数を書く（重なる月は飛ばす）。最多の回数は黄色の太字。
  TUI と同じく Home には出さない。ブラウザ版は枠の幅に合わせて棒を細くするので、古い年・月は切らない。
- **TrackData の並べ替え**: 見出しを押すとその列で昇順、もう一度押すと降順。空欄はどちらでも末尾、
  Artist は ArtistData の並び順。All / SOTY / AOTY を切り替えても並べ替えはそのまま。
- **Ranking > Writer**: 曲数 / 再生回数と Role の絞り込みはチップで切り替える。並べていない方の順位と、
  いちばん再生した曲（Top Track）も出す。WriterData を登録した作家は太字。

ブラウザ版だけのもの:

- **作家の Instagram**: Writer検索結果の Writer Data に、Genius に登録されている Instagram へのリンクを出す。
  「▸ Posts」を押すと、プロフィールの埋め込み（`instagram.com/<user>/embed/`。最新6投稿）を Songs の上に開く。
  開いたままにしたかはブラウザに覚えておく。押すまでは instagram.com に何も送らない。
  ユーザー名は本名義、無ければ Aka の名前の Genius artist ID から引く（`writer_genius` に ID がある作家だけ）。
  サーバーの config.toml に `[genius] access_token` が無いと出ない。

## API

| エンドポイント | 返すもの |
| --- | --- |
| `GET /api/home` | 今日の曲の詳細 (`SongDetail`。`monthly_plays` は null) |
| `GET /api/search/track?artist=&track=` | 曲詳細 + 月ごとの再生回数 `monthly_plays`（`"YYYY-MM"` → 回数） |
| `GET /api/search/writer?name=` | Writer統計・順位（`plays` 行を含む）・年別・曲リスト（各曲に `plays`） |
| `GET /api/view/{log,credits,tracks,artists,writers}` | 各テーブル（tracks は `?filter=soty\|aoty`、各曲に `plays`） |
| `GET /api/ranking/writers?by=songs\|plays&role=` | Ranking > Writer の並び（`songs_rank` / `plays_rank` / `top` / `known`） |
| `GET /api/suggest/{writers,artists,tracks}?q=&artist=` | 入力補完 |
| `GET /api/writer/instagram?name=` | 作家の Instagram のユーザー名 `handle`（Genius の `instagram_name`。無ければ null。結果をキャッシュ） |
| `GET /api/art?url=<spotify url>` | Spotify oEmbed のジャケットURL（結果をキャッシュ） |

TUI との同期用（`[web] token` があるときだけ。`Authorization: Bearer <token>` が要る）:

| エンドポイント | 用途 |
| --- | --- |
| `POST /api/sync/op` | TUI からの書き込み1つ（`src/sync/mod.rs` の `Op`）。返すのは書き込み後の通し番号 |
| `GET /api/sync/state` | kpop.db の通し番号、play_log の最後の rowid、ListenBrainz の同期のエラー |
| `GET /api/sync/snapshot` | kpop.db 全体（`VACUUM INTO` で取った写し）。通し番号はヘッダー `x-kpop-rev` |
| `GET /api/sync/plays?after=&limit=` | rowid が after より後の再生と、after 以下の件数（写しの食い違いの確かめ用） |

## 未実装

書き込み系（Input / AutoAdd / Genius スクレイピング / Quiz）はTUI版のみ。
ブラウザ版は読み取り専用（TrackData の SOTY / AOTY の切り替えなども TUI のみ）。
曲の再生（`c` / `x`）もできないので、Spotify で開くリンクを使う。
