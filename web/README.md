# kpop-web — ブラウザ版

`kpop.db` をスマホのブラウザから閲覧・検索できるようにしたもの。Tailscale 経由で tailnet 内にだけ公開する。
ブラウザから書き込めるのは曲の説明・Full Credits・ジャンルと、ジャンルの名前・説明・時期・地域・種類だけ（サーバーに `[web] edit_token` があるとき。[曲の説明・Full Credits の編集](#曲の説明full-credits-の編集)・[ジャンル](#ジャンル)）。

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
| `#/view/genres` | ジャンルの一覧（時期・地域・種類、曲の数、説明があるか） |
| `#/genre/<genre>` | ジャンルのページ（Era・Region・Type の枠 + 説明（Markdown）+ そのジャンルの曲。新しい順） |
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

## 曲の説明・Full Credits の編集

サーバーの config.toml に `[web] edit_token` があると、曲の画面（Home・曲検索）の Description と Full Credits に「✎ 編集」が出る。
曲の画面の下半分は、広い画面では左に Credits（登録済みのクレジット）、右に Description（上）と Full Credits（下。貼ったままの詳しいクレジット）。
狭い画面では Description → Credits → Full Credits の順に縦に並ぶ。
初めて押したときに edit_token を聞かれ、そのブラウザの localStorage に覚える（違えば忘れて聞き直す）。

- **Description:** 貼った文章をそのまま保存し、改行もそのまま出す。空にして保存すると消える。
  サーバーの config.toml に `[translate] claude` があれば、保存したあとサーバーが日本語に訳す（下の「説明の日本語訳」）。
- **Full Credits:** Melon のアルバム紹介などから、その曲の詳しいクレジット（Synth・Bass・Mixed by など、Credits に登録しないものも）を
  貼って保存し、そのまま出す。読み取って Credits（credit_data）を書き換えることはしない（Credits を直すのは TUI）。空にして保存すると消える。

書き込みは JSON だけを受け付け、edit_token を `Authorization: Bearer` で要る。
別のサイトのページからは、ブラウザが送る前の確認（CORS の preflight）で止まるので、tailnet 内のブラウザを踏み台にされても書き込めない。
edit_token は TUI 用の `[web] token` とは別にし、ブラウザに置く鍵でできることを曲の説明・Full Credits・ジャンルとジャンルの名前・説明・時期・地域・種類に限っている。

## ジャンル

ジャンルは今までどおり `track_data.genres`（`Pop,HIPHOP` のようなカンマ区切り）に置き、TUI と同じものを読み書きする。
`#Pop` のようなジャンルのタグ（曲の画面の TrackData、View > TrackData・View > Genre）を押すと、そのジャンルのページに飛ぶ。

- **ジャンルのページ**（`#/genre/<genre>`）: 上から Era・Region・Type の3つの枠（広い画面では横に並ぶ）、説明、
  そのジャンルの曲（新しい順。見出しを押すと並べ替え）。
  ジャンル名は書いたままで比べる（`Pop` と `pop` は別）。同じ曲がアルバム違いで何行かあっても1回だけ出す。
- **ジャンルの説明**: 説明の「✎ 編集」で Markdown を書く（見出し・太字・箇条書き・リンク・表・打ち消し線）。改行1つでも改行する。
  サーバーで HTML にして出す（`src/markdown.rs`）。生の HTML は書いた文字のまま出し、リンク・画像の先は http / https / mailto と
  スキームの無いもの（`#/genre/Pop` など）だけ通す。外へのリンクは新しいタブで開く。空にして保存すると消える。
  説明は `genre_note` に入る（曲か説明のあるジャンルだけ書ける）。
- **ジャンル名の変更**: ジャンルのページの見出しの「✎ 名前」。そのジャンルの曲すべての `genres` の名前と、
  説明・時期・地域・種類（`genre_note` の行）をまとめて書き換え、新しい名前のページに移る（前の名前のページは履歴から消える）。
  名前の規則は曲のジャンルと同じ（空白・カンマは使えない、40文字まで、頭の `#` は落とす）。大文字・小文字だけの変更もできる。
  既にあるジャンル名にすると、曲はそちらにまとめる（同じ曲に2つ並んだら1つにする）。入力中に「#X（N曲）にまとめます」と出る。
  両方のジャンルに説明か時期・地域・種類があるとまとめられない（どちらかを消してから）。大文字・小文字だけ違うジャンルがあれば知らせる。
  ほかのジャンルの説明に書いた `#/genre/<前の名前>` のリンクは書き換えない。
- **時期・地域・種類**: ジャンルのページの説明の上の Era・Region・Type の枠（まだ書いていない枠は「—」）。
  どの枠の「✎ 編集」を押しても3つとも入力欄に替わり、枠の下の「保存」でまとめて保存する。空にした欄は消える。
  書いたまま保存する自由な文字（`1980年代後半`・`米国・ボルチモア`・`Bass Music` など。空白・改行は1つの空白にまとめ、60文字まで）。
  入力欄には、ほかのジャンルに書いた値を候補に出す（表記をそろえるため）。
  Enter で保存、Esc でやめる。書けるのは説明と同じく、曲か説明などのあるジャンルだけ。
  View > Genre には列（Era / Region / Type）として出る（見るだけ）。見出しを押すとその列で並べ替え、絞り込みの入力はこの3つの値にも当たる。
  説明と同じ `genre_note` の行に入る（説明が無くて時期だけ、という行もある）。TUI の View > Genre には出していない。
- **曲のジャンルの編集**: 曲の画面の TrackData の「✎ ジャンル」。ジャンルをタグで並べて × で外し、入力欄で Enter かカンマ（`、` も）を押すと足す。
  今あるジャンルを候補に出し（何も打っていなければ曲の多いものから15個）、大文字・小文字だけ違う名前は今ある書き方にそろえる
  （`hiphop` → `HIPHOP`）。頭の `#` は落とす。書き換えるのは `genres` 列だけで、BPM・Release などには触らない。
  ジャンル名に空白は使えない（`Baltimore Club` ではなく `BaltimoreClub`）。空白を打つとその場で理由を出し、足しも保存もしない
  （TUI の TrackData のフォームとサーバーも同じ規則で断る）。
  TrackData の行が無い曲には、ジャンルだけの行を作る。
- TUI の TrackData のフォームは、保存するとジャンルも含めて行ごと書き込む（ジャンルの欄は写しから読んだ値）。
  ブラウザでジャンルを変えてから TUI が写しを取り直す（60秒ごと）前に、TUI で同じ曲の TrackData を保存すると、ジャンルは前の値に戻る。

## 説明の日本語訳

サーバー（dynabook）の Claude Code を `claude -p` で動かして訳す（Claude API は使わない。Claude Code にログインした契約で動く）。

- 説明を保存すると訳すスレッドが起き、1件ずつ訳して `track_note.description_ja` に入れる。
  起動したときにも、訳の無い説明を拾って訳す。
- 訳している間、画面には「日本語訳を作っています…」と出て、3秒ごとに `/api/note` を見に行く。
  訳が入ると、見出しの「Description」の右に「原文 / 日本語」の切り替えが出る（選んだほうはそのブラウザに覚える。既定は日本語）。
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
| `GET /api/genres` | ジャンルの一覧（`{genre, songs, has_note, era, region, kind}`。曲の多い順。`has_note` は説明があるか） |
| `GET /api/genre?name=` | ジャンルのページ（`note`（説明 `description` と、それを HTML にした `html`、`era`・`region`・`kind`。どれも無ければ null）と曲 `songs`（各曲に `plays`）、`editable`） |

ブラウザからの書き込み用（`[web] edit_token` があるときだけ。無ければ 404。`Authorization: Bearer <edit_token>` と JSON の body が要る）:

| エンドポイント | 用途 |
| --- | --- |
| `GET /api/edit/check` | edit_token が合っているか（ブラウザで覚える前に確かめる） |
| `PUT /api/edit/note` | 曲の説明か Full Credits を書き換える（`{artist, track, description?, credits_text?}`。送った欄だけ。空なら消す）。返すのは書き換えたあとの `note` |
| `PUT /api/edit/track-genres` | 曲のジャンルを書き換える（`{artist, track, genres: [...]}`。空なら消す。空白・カンマ入り・41文字以上・21個以上は 400）。返すのは `{genres}` |
| `PUT /api/edit/genre-name` | ジャンル名を変える（`{from, to}`。曲の `genres` と `genre_note` の行。to が既にあれば曲はそちらにまとめる。名前の規則に合わなければ 400、from が無ければ 404、両方に説明などがあれば 409）。返すのは `{genre, songs}`（新しい名前と書き換えた曲の数） |
| `PUT /api/edit/genre-note` | ジャンルの説明か時期・地域・種類を書き換える（`{genre, description?, era?, region?, kind?}`。送った欄だけ。`era`・`region`・`kind` は3つまとめて送る。空なら消す。説明は Markdown。時期などは61文字以上で 400。曲も説明なども無いジャンルは 404）。返すのは書き換えたあとの `note`（`html` 付き。全部消えたら null） |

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
ブラウザ版で書き込めるのは曲の説明・Full Credits・ジャンルと、ジャンルの名前・説明・時期・地域・種類だけ（Credits・TrackData の BPM や SOTY / AOTY の切り替えなども TUI のみ）。
曲の再生（`c` / `x`）もできないので、Spotify で開くリンクを使う。
