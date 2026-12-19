# kpop-web — ブラウザ版

`kpop.db` をスマホのブラウザから閲覧・検索できるようにしたもの。Tailscale 経由で tailnet 内にだけ公開する。
ブラウザから書き込めるのは曲の説明とクレジットだけ（サーバーに `[web] edit_token` があるとき。[曲の説明・クレジットの編集](#曲の説明クレジットの編集)）。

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
| `#/` | Today's Drops（TUIのMainMenuと同じ選曲ロジック）+ TrackData + Around-The-Day Drops + Credits + Description + Full Credits |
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

## 曲の説明・クレジットの編集

サーバーの config.toml に `[web] edit_token` があると、曲の画面（Home・曲検索）の Description と Full Credits に「✎ 編集」が出る。
曲の画面の下半分は、広い画面では左に Credits（登録済みのクレジット）、右に Description（上）と Full Credits（下。貼ったクレジットの原文）。
狭い画面では Description → Credits → Full Credits の順に縦に並ぶ。
初めて押したときに edit_token を聞かれ、そのブラウザの localStorage に覚える（違えば忘れて聞き直す）。

- **Description:** 貼った文章をそのまま保存し、改行もそのまま出す。空にして保存すると消える。
  サーバーの config.toml に `[translate] claude` があれば、保存したあとサーバーが日本語に訳す（下の「説明の日本語訳」）。
- **Full Credits（クレジットの編集）:** Melon のアルバム紹介などからその曲のクレジットを貼ると、サーバーが読み取って（`src/credit_text.rs`）
  1件ずつ「Role・貼った名前・登録する名前」を出す。確かめて「N件で置き換える」を押すと、その曲の credit_data を置き換える。
  - 読み取る見出し: `Lyrics` / `Korean Lyrics by` / `Rap Making` / `작사` → lyricist、`Composed by` / `Composition` / `Music by` / `작곡` → composer、
    `Arranged by` / `Arrangement` / `Instrumental and Programming` / `편곡` → arranger、`Written by` / `Words & Music by` → writer。
    `작사/작곡: A` のように並べた見出しは両方の Role、`작사 : A / 작곡 : B` のように1行に2つあればそれぞれ読む。
    `Producer` や `Mixed by`、曲紹介の文は読まない（「読み取らなかった行」に出る）。
  - 登録する名前は DB にある名前の候補から選ぶ（Genius 式の `Seo Ji Eum (서지음)` に `서지음` を当てるなど）。
    候補は、前に当て直した名前 → 同じ名前 → 括弧の外か中が同じ → 単語2つ以上が頭から同じ（`Audun Agnar` と `Audun Agnar Guldbrandsen`）の順。
    当たらなければ「新しい作家」になり、その曲に今入っている名前からも選べる（`라이언전` → `Ryan S. Jhun`）。
    いちばん上から選び直した当て先は覚えて、次から最初の候補にする（`credit_name_map`）。
  - 置き換えで外れるクレジットは「今のクレジットから外れるもの」に出る。チェックを外した行は登録しない。
  - 曲が Log で動かないよう、今ある行を前から書き換える（日付・アルバムも引き継ぐ）。並びは Lyricist → Composer → Arranger → Writer。
    増減した作家の Count も数え直す。貼った原文は track_note に残り、次に開いたときの入力欄に入る。

書き込みは JSON だけを受け付け、edit_token を `Authorization: Bearer` で要る。
別のサイトのページからは、ブラウザが送る前の確認（CORS の preflight）で止まるので、tailnet 内のブラウザを踏み台にされても書き込めない。
edit_token は TUI 用の `[web] token` とは別にし、ブラウザに置く鍵でできることを曲の説明・クレジットに限っている。

## 説明の日本語訳

サーバー（dynabook）の Claude Code を `claude -p` で動かして訳す（Claude API は使わない。Claude Code にログインした契約で動く）。

- 説明を保存すると訳すスレッドが起き、1件ずつ訳して `track_note.description_ja` に入れる。
  起動したときにも、訳の無い説明を拾って訳す。
- 訳している間、画面には「日本語訳を作っています…」と出て、3秒ごとに `/api/note` を見に行く。
  訳が入ると「原文 / 日本語」の切り替えが出る（選んだほうはそのブラウザに覚える。既定は日本語）。
- 説明を書き換えると訳は消えて訳し直す。同じ文章で保存し直しただけなら訳は残す。
  訳している間に書き換わったら、前の文章の訳は入れない。
- 訳せなかったとき（ログインが切れた・claude が無いなど）は「日本語訳に失敗しました」と出て、
  1分 → 10分 → 1時間 → 以後6時間ごとにやり直す。理由は `journalctl --user -u kpop-web` に出る。
- claude には道具（ファイル・コマンド・Web）を渡さず、MCP・設定ファイル・スラッシュコマンドも読ませず、空のディレクトリで動かす。
  貼った文章に何が書いてあっても、訳文が返るだけ（指示は `src/translate.rs` の `SYSTEM_PROMPT`）。

準備（dynabook で一度だけ）: `~/.local/bin/claude` を起動して `/login` でログインし、config.toml に次を書いて kpop-web を再起動する。
SSH 越しだと `claude auth login` にはコードを貼る欄が無い。`/login` でもコードを貼れないときは、dynabook の tmux の中で
`claude` を起動し、別の端末から `tmux send-keys -t <session> -l "$(cat コードを保存したファイル)"` で打ち込む（貼り付けでなく入力として届く）。

```toml
[translate]
claude = "/home/<user>/.local/bin/claude"
```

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
| `GET /api/note?artist=&track=` | 曲の説明 `note` と日本語訳の様子 `translation`（訳が入るまで画面が見に来る） |

ブラウザからの書き込み用（`[web] edit_token` があるときだけ。無ければ 404。`Authorization: Bearer <edit_token>` と JSON の body が要る）:

| エンドポイント | 用途 |
| --- | --- |
| `GET /api/edit/check` | edit_token が合っているか（ブラウザで覚える前に確かめる） |
| `PUT /api/edit/note` | 曲の説明を書き換える（`{artist, track, description}`。空なら消す）。返すのは書き換えたあとの `note` |
| `POST /api/edit/credits/preview` | 貼ったクレジットを読み取り、名前の候補と今のクレジットを返す（`{artist, track, text}`。書き込まない） |
| `PUT /api/edit/credits` | 曲のクレジットを置き換える（`{artist, track, text, credits: [{role, name, written}]}`。`written` は当て直したときだけ） |

曲詳細（`/api/home`・`/api/search/track`）には `note`（`description`・`description_ja`・`credits_text`）、
`editable`（edit_token があるか）、`translation`（`"pending"` 訳している / `"failed"` 訳せなかった / 訳がある・訳さないときは null）も入る。

TUI との同期用（`[web] token` があるときだけ。`Authorization: Bearer <token>` が要る）:

| エンドポイント | 用途 |
| --- | --- |
| `POST /api/sync/op` | TUI からの書き込み1つ（`src/sync/mod.rs` の `Op`）。返すのは書き込み後の通し番号 |
| `GET /api/sync/state` | kpop.db の通し番号、play_log の最後の rowid、ListenBrainz の同期のエラー |
| `GET /api/sync/snapshot` | kpop.db 全体（`VACUUM INTO` で取った写し）。通し番号はヘッダー `x-kpop-rev` |
| `GET /api/sync/plays?after=&limit=` | rowid が after より後の再生と、after 以下の件数（写しの食い違いの確かめ用） |

## 未実装

書き込み系（Input / AutoAdd / Genius スクレイピング / Quiz）はTUI版のみ。
ブラウザ版で書き込めるのは曲の説明とクレジットだけ（TrackData の SOTY / AOTY の切り替えなども TUI のみ）。
曲の再生（`c` / `x`）もできないので、Spotify で開くリンクを使う。
