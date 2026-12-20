# kpop-tui

作詞・作曲・編曲などの**作家クレジット**を軸に、K-POP曲の自作データベースを管理するターミナルアプリ。
Genius からクレジットを、songbpm.com から BPM を取り込み、Writer ごとの曲数・順位・年別推移をテーブルで眺められる。

- Vim ライクなキー操作の TUI（ratatui + crossterm）
- データは SQLite（`kpop.db`）1ファイル
- Spotify のお気に入りから新しい曲をまとめて取り込む **AutoAdd**
- spotatui 経由で曲を再生しながら閲覧、イントロ当ての **Quiz**
- 曲ごとの**再生回数**（過去分は Spotify のデータダウンロード、以降は ListenBrainz）
- DB は自宅サーバー（dynabook）の `kpop-web` が持ち、TUI は手元の写しを読んで書き込みだけ送る
  （[サーバー（dynabook）](#サーバーdynabook)）
- 同じ DB をスマホなどから閲覧できるブラウザ版（[web/README.md](web/README.md)）

## 必要なもの

| 用途 | 必要なもの |
| --- | --- |
| ビルド | Rust（edition 2021） |
| AutoAdd・再生・Quiz | [spotatui](https://github.com/LargeModGames/spotatui)（認証済みであること） |
| SQL ダンプの push | `python3`、`git`、データ用リポジトリ `kpop-tui-data` |
| 再生回数 | Spotify と連携した ListenBrainz アカウント（YouTube は Web Scrobbler から）、Spotify の拡張ストリーミング再生履歴 |
| サーバー・ブラウザ版の公開 | Tailscale（TUI を動かすマシンとサーバーが同じ tailnet にいること） |

spotatui が無くても、手動入力・検索・閲覧は使える。

## インストール

```bash
git clone git@github.com:shurto11/kpop-tui.git ~/ssd/tui/kpop-tui
cd ~/ssd/tui/kpop-tui
cargo install --path .     # kpop-tui と kpop-web が ~/.cargo/bin に入る
kpop-tui
```

### データの置き場所

データディレクトリは既定で `~/ssd/tui/kpop-tui/`（`src/lib.rs` の `data_dir()`）。
環境変数 `KPOP_DATA_DIR` があればそこを使う（サーバーでは `~/kpop-tui`）。
どこから起動しても、以下はこのディレクトリから読み書きされる。

```
~/ssd/tui/kpop-tui/
├── config.toml              設定（初回起動時にデフォルト値で自動生成）
├── kpop.db                  SQLite データベース（[server] があればサーバーの写し）
├── plays.db                 再生ログ（再生回数用。[server] があればサーバーの写し）
├── backup/                  終了時に書き出される CSV（[server] が無いときだけ）
└── scripts/backup-data.sh   終了時に実行される SQL ダンプ push（[server] が無いときだけ）
```

## 設定（config.toml）

```toml
[genius]
access_token = "..." # Genius 公式 API の Client Access Token

[database]
path = "kpop.db"     # データディレクトリからの相対パス

[listenbrainz]       # 無ければ再生回数の同期をしない
user = "..."         # ListenBrainz のユーザー名（公開 API なのでトークンは要らない）

[server]             # TUI 側: DB を持つサーバー。無ければ手元の kpop.db を直接使う
url = "https://dynabook.tail03bd8e.ts.net:8788"
token = "..."        # サーバーの [web] token と同じもの

[web]                # サーバー側（kpop-web）: あれば DB の正として TUI からの書き込みを受け付ける
token = "..."        # `openssl rand -hex 32` などで作る
edit_token = "..."   # あればブラウザ版から曲の説明・Full Credits・ジャンル、ジャンルの名前・説明・時期・地域・種類を書き込める（token とは別のもの）

[translate]          # サーバー側（kpop-web）: あればブラウザ版で貼った曲の説明を日本語に訳す
claude = "/home/<user>/.local/bin/claude"  # Claude Code（ログイン済みのもの）。systemd から動かすので絶対パスで
# model = "sonnet"   # claude --model に渡す。無ければ Claude Code の既定
```

`access_token` は [Genius の API Clients](https://genius.com/api-clients) でクライアントを作り、
「Generate Access Token」で出る Client Access Token を書く（空なら環境変数 `GENIUS_ACCESS_TOKEN` を見る）。
Genius の曲ページとサイト内 API は Cloudflare でブラウザ以外を弾くので、公式 API だけを使う。

## 画面構成

```
MainMenu ─ Today's Drops
├── Input
│   ├── AutoAdd      Spotify のお気に入りから一括追加
│   ├── CreditData   Artist / Track を入力して Genius から取り込み
│   ├── TrackData    BPM・長さ・Spotify URL・Release・Genre を入力
│   ├── ArtistData   Label / Memo
│   ├── WriterData   作家のプロフィール
│   └── WriterAka    同一人物の別名を紐付け
├── Search
│   ├── WriterSearch 作家ごとの統計と曲リスト
│   └── TrackSearch  曲ごとのクレジットと TrackData（年・月ごとの再生回数付き）
├── View
│   ├── Log          入力順（新しい順）
│   ├── CreditData   Artist 順 → 日付順
│   ├── TrackData    全件 / SOTY / AOTY、列ごとに並べ替え可（再生回数付き）
│   ├── Genre        ジャンルの一覧 → ジャンルのページ（説明と曲）
│   ├── ArtistData   Label 順（並べ替え可）
│   └── WriterData
├── Ranking
│   └── Writer       作家を曲数 / 再生回数で並べる（Role で絞り込み可）
└── Quiz             10 問のイントロ当て
```

### MainMenu（Today's Drops）

今日と同じ月日にリリースされた曲を1曲ランダムに選び、クレジット・TrackData・
Spotify のジャケット（ASCII アート）を表示する。該当曲がなければ最新の曲を表示する。
あわせて、その曲のリリース日の前後1日に出た曲を **Around-The-Day Drops** として並べる。

### 曲の説明・Full Credits（読むだけ）

MainMenu（とその下の Input / Search / View / Ranking のメニュー）と TrackSearch の曲の画面には、
ブラウザ版で書いた曲の **Description**（説明）と **Full Credits**（貼ったままの詳しいクレジット）も出す。
TUI からは書き換えない（書くのはブラウザ版だけ。[ブラウザ版（kpop-web）](#ブラウザ版kpop-web)）。
どちらも無い曲では枠を出さず、画面は今までと同じ。

- MainMenu ではメニューの右に Description と Full Credits を横に並べる。
  TrackSearch では下半分の左に Credits、右に Description（上）と Full Credits（下）（ブラウザ版の広い画面と同じ）。
- 説明に日本語訳があれば訳を出し、`t` で原文と切り替える（枠の見出しの `原文/日本語` の黄色いほうを出している）。
- 枠に収まらないときは `Tab` で枠を選び（枠線が黄色になる）、`j` / `k`・`Ctrl+d` / `Ctrl+u`・`gg` / `G` でスクロールする。
  枠の右下にどこを見ているか（`1-6/9` なら9行のうち1〜6行目）を出す。もう一度 `Tab` を押すと次の枠、最後の枠の次は一覧に戻る。
- 日本語・韓国語はどこでも折り返し、英語などは単語の切れ目で折り返す。句読点・閉じ括弧は行頭に来ないよう前の文字と一緒に送る。

### Input

- **AutoAdd** — Spotify のお気に入りのうち、Log の最新曲より後に追加された曲を候補にする
  （最新曲がお気に入りに無ければ全件）。各曲について:
  1. Genius 公式 API で曲を検索する。翻訳・ローマ字表記のページを除き、
     名前から組み立てた URL（括弧・`feat.`・` - Japanese Ver.` などを段階的に除去）と一致する曲、
     次にアーティスト名が合って曲名が近い曲を採る。
  2. songbpm.com から BPM 候補を取り、Spotify ID が一致するものを優先して並べる。

  行の状態は `[✓]` あり / `[✗]` 見つからない / `[!]` 通信・トークンのエラー /
  `[dup]` 登録済み / `artist not registered` ArtistData 未登録。
  ✗ の行は Track・Artist を手で直すか、候補から外す。
  `Enter` で、お気に入りに入れた古い順に CreditData と TrackData へまとめて追加する。
  ArtistData 未登録のアーティストが残っている間は追加できない。
- **CreditData** — Artist と Track を入力すると Genius 公式 API で曲を検索し、
  lyricist / composer / arranger / writer のクレジットを1人1行で登録する。
  アーティストが ArtistData に無ければ、そのまま ArtistData の入力に移る。

  AutoAdd・CreditData どちらも、取り込み時に作家の **Genius artist ID** を記録する。
  Genius では改名で名前や URL が変わっても ID は変わらないので、
  既に別の名前で入っている作家と ID が一致すれば WriterAka に自動で紐付ける（追加時のメッセージに `Aka: ...` と出る）。
- **TrackData** — TrackData が未入力の曲を Artist → Track の順に選ぶと、
  songbpm.com から Duration・BPM・Spotify URL を取得してフォームに入れる。
  BPM は「半分 / そのまま / 倍 / MIXX」から選ぶ（サイトの値は倍・半分にずれていることがあるため）。
- **ArtistData** — レーベルとメモ。
- **WriterData** — 本名・生年月日・出身・職業・所属・デビュー・メモ。
- **WriterAka** — クレジット名どうしで単語が一致するペアを一覧にし、`Space` で同一人物として紐付ける。
  紐付けた名前は WriterSearch で合算される。
  Genius artist ID が同じペアは自動で紐付くので一覧に出ない。
  ここで扱うのは ID では判定できないもの（Genius 側で同じ人のページが分かれている、ID 未取得など）。

### Search

- **WriterSearch** — Role 別の曲数と作家内での順位、SOTY / AOTY の曲数、年別の曲数、
  WriterData、関わった曲のリストを表示する。
  Statistics の `plays` 行は関わった曲の再生回数の合計とその順位（Ranking > Writer と同じ）で、
  曲のリストにも曲ごとの再生回数を出す。
- **TrackSearch** — Artist → Track を補完付きで選び、Role ごとの作家とその曲数、TrackData を表示する。
  MainMenu と同じ Around-The-Day Drops と、その曲の再生回数（Plays）も並べる。

### View

- **Log / CreditData / TrackData / ArtistData / WriterData** — 各テーブルの一覧。
- **Genre** — ジャンルの一覧（曲の数、説明があるか `✓`）。曲の多い順（同じなら名前順。ブラウザ版の View > Genre と同じ）。
  `l` / `Enter` でジャンルのページに移る。ジャンルのページは上にジャンルの説明、下にそのジャンルの曲（新しい順。再生回数付き）。
  曲の行で `l` / `Enter` を押すと TrackSearch と同じ曲の画面に移る。
  説明はブラウザ版で書いた Markdown を、見出し・太字・箇条書き・表などは文字の飾りや記号で、リンクは飛び先を添えて出す
  （生の HTML は書いた文字のまま）。読むだけで、書き換えるのはブラウザ版。長ければ曲の画面と同じく `Tab` で選んでスクロールする。

### Ranking

- **Writer** — 作家を、関わった曲数か、その曲の再生回数の合計の多い順に並べる（`Tab` で切り替え）。
  `r` / `R` で Role（lyricist / composer / arranger / writer）を絞り込むと、その Role で関わった曲だけを数える。
  WriterAka で紐付けた名前は合算し、順位は WriterSearch の Statistics と同じ数え方（同数は同順位）。
  並べていない方の順位も出すので、曲数のわりによく聴いている作家などが分かる。
  いちばん再生した曲（Top Track）も並べる。WriterData を登録した作家は白で出す。

### Quiz

Spotify URL のある曲からランダムに10問出題し、自動で再生する。
Artist → Track を補完から選んで答える。`p` でパス。

## キー操作

### 共通（ノーマルモード）

| キー | 動作 |
| --- | --- |
| `j` / `k` | 下 / 上に移動 |
| `l` / `Enter` | 選択・決定 |
| `h` / `Esc` | 戻る |
| `gg` / `G` | 先頭 / 末尾へ |
| `Ctrl+d` / `Ctrl+u` | 半ページ下 / 上 |
| `/` → `n` / `N` | 一覧内を検索 → 次 / 前の一致 |
| `i` | 入力モード（入力画面） |
| `c` / `x` | カーソル位置の曲を Spotify で再生 / 一時停止 |
| `←` / `→`（再生中） | 10秒戻す / 進める |
| `q` | MainMenu に戻る |
| `Q` / `Ctrl+C` | 終了 |

### 入力モード

| キー | 動作 |
| --- | --- |
| `Tab` | 補完候補を選ぶ |
| `Enter` | 確定 |
| `Esc` | ノーマルモードへ |
| `Ctrl+C` | 入力を取り消す |

### 画面ごと

| 画面 | キー |
| --- | --- |
| AutoAdd | `e` 編集（編集中 `Tab` で Track ⇄ Artist）、`d` 候補から外す、`r` お気に入りを全件出し直す（`d` で外した曲も戻る）、`R` BPM 再取得、`o` Genius を開く、`Tab` 下の TrackData 枠へ（`j`/`k` で項目、`h`/`l` で候補・BPM・Release を選択）、`Enter` 一括追加、`Esc` 取得中なら中断 |
| TrackData 入力 | `a` 次の BPM 候補、`r` BPM 再取得、`R` 別のアーティスト名で再取得、`d` フィールドを空にする |
| Log | `e` アルバム名を編集、`d` 曲を削除、`r` 削除を取り消す、`l` 作家へ |
| CreditData | `l` 作家へ |
| TrackData | `h`/`l` 列を移動、`s` 選択中の列で並べ替え（押すたびに昇順 ⇄ 降順）、`S` / `A` SOTY / AOTY で絞り込み（並べ替えはそのまま）、`y` Album 列なら AOTY・Track 列なら SOTY を切り替え、`Enter` 詳細、`e` 編集 |
| Genre | `l` / `Enter` ジャンルのページへ |
| ジャンルのページ | `l` / `Enter` 曲の詳細、`c` 再生、`Tab` 説明の枠を選ぶ（選んでいる間は `j`/`k`・`Ctrl+d`/`Ctrl+u`・`gg`/`G` でスクロール） |
| ArtistData | `v` ビジュアルモード（`j`/`k` で並べ替え、`d` 削除）、`e` 編集、`u` / `Ctrl+r` 元に戻す / やり直す |
| WriterData | `l` 曲一覧、`e` 編集 |
| Ranking > Writer | `Tab` 曲数 ⇄ 再生回数、`r` / `R` Role の絞り込み（全 Role → lyricist → composer → arranger → writer）、`l` / `Enter` 作家へ、`c` その作家のいちばん再生した曲を再生 |
| MainMenu・TrackSearch 結果 | `Tab` Description / Full Credits の枠を選ぶ（選んでいる間は `j`/`k`・`Ctrl+d`/`Ctrl+u`・`gg`/`G` でスクロール）、`t` 説明の原文 ⇄ 日本語訳 |
| WriterSearch 結果 | `l` 曲の詳細、`e` WriterData を編集 |
| WriterAka | `Space` 紐付けの切り替え、`d` ペアを一覧から外す |
| Quiz | `i` 回答入力、`p` パス |

画面下のフッターに、その画面で使えるキーが常に表示される。

## 再生回数

View > TrackData の Plays 列に、曲ごとの再生回数を出す。
Search > TrackSearch の Plays 枠には、その曲の年ごとの再生回数を横棒で、月ごとの再生回数を縦棒で出す
（最初に再生した月から今月まで。枠に入りきらない古い年・月は切る）。多い月3つは棒の下に回数も書く。
3つの元データを足し合わせる。

Ranking > Writer の再生回数は、作家ごとに関わった曲の再生回数を足したもの（Search > WriterSearch の `plays` 行も同じ）。

| 期間 | 元データ | 取り込み |
| --- | --- | --- |
| 過去 | Spotify のデータダウンロード（拡張ストリーミング再生履歴） | `--import-spotify-history` で一度だけ |
| 〜2026-11 | Last.fm の scrobble | 取り込み済み（もう取らない） |
| それ以降 | ListenBrainz（Spotify 連携と、YouTube を送る Web Scrobbler） | サーバーが1分ごと（[server] が無ければ TUI 起動中に。`--sync-listenbrainz` でも可） |

- 元データどうしで重なる期間は、前の元データの最後の再生より後だけを数える（二重に数えない）。
  データダウンロードを後から取り込み直すと、その期間は scrobble ではなくデータダウンロードで数える。
- Last.fm は 2026年12月から API の読み取りが Pro 必須になった（scrobble の送信は無料のまま）ので、取り込みを止めた。
- ListenBrainz の Spotify 連携は再生を数時間遅れて取り込むことがあるので、同期のたびに前日分から取り直す
  （毎分見るのは件数だけで、増えたときだけ再生を取る）。Spotify 連携の再生の時刻は聴き終えた時刻なので、
  曲の長さを引いて開始時刻に揃える。
- データダウンロードは30秒以上聴いた再生だけを数える（Spotify 自身が1再生と数える基準）。
  30秒未満の再生も取り込み、下の名前の対応を覚えるのにだけ使う。
- 曲との突き合わせは、Spotify のトラックID（データダウンロードと ListenBrainz の Spotify 連携）か、
  名前（Last.fm と YouTube）で行う。
  Genius と Spotify で曲名の書き方が違う（`여우비 (Crush)` と `Crush` など）ので、括弧の外・中や
  連名の1人ずつでも比べる。Remix・Japanese Ver. などの版違いは別の曲として数えない。
  データダウンロードで ID が一致した曲の Spotify 側の名前を覚えておき、別 ID の同じ曲や名前しか無い再生の照合にも使う
  （連名の曲は Spotify 側で先頭の名義になる。KISS OF LIFE の `Superpower` は VALORANT 名義など）。

### 準備

1. [ListenBrainz](https://listenbrainz.org/) のアカウントを作り、Settings → Connect services で Spotify を連携する
   （再生履歴の記録を有効にする）。連携より前の再生は直近50曲しか入らないので、データダウンロードより先に連携しておく。
2. YouTube の再生も数えるなら、Chrome の [Web Scrobbler](https://web-scrobbler.com/) の送信先に ListenBrainz を追加する
   （ListenBrainz の設定にある User token を入れる）。ListenBrainz 側で Last.fm は接続しない
   （Spotify と Web Scrobbler の再生が Last.fm 経由でも届き、同じ再生が2回入る）。
3. `config.toml` の `[listenbrainz]` にユーザー名を書く。
4. Spotify の[プライバシー設定](https://www.spotify.com/account/privacy/)で **Extended streaming history** を申請する（届くまで最大30日）。
   届いた zip を展開し、`kpop-tui --import-spotify-history <展開したフォルダ>` で取り込む。

Spotify は 2026年7月から連携の有効期限を6か月にしたので、ListenBrainz 側でも半年ごとに再接続が要るはず。
切れている間の再生は数えられない。

## データベース

| テーブル | 内容 |
| --- | --- |
| `credit_data` | クレジット。1曲 × 1作家 × 1 Role で1行（artist, label, date, album, track, role, name, count） |
| `track_data` | 曲ごとの追加情報（duration, bpm, spotify, is_title, is_prerelease, is_soty, is_aoty, genres） |
| `artist_data` | アーティスト（label, memo, sort_order） |
| `writer_data` | 作家のプロフィール |
| `writer_aka` | 同一人物の別名（primary_name ↔ alias_name） |
| `aka_dismissed` | WriterAka で一覧から外したペア |
| `writer_genius` | クレジット名 → Genius artist ID |
| `track_note` | 曲の説明とその日本語訳、ブラウザ版の Full Credits に貼った詳しいクレジット（artist, track, description, description_ja, credits_text） |
| `genre_note` | ブラウザ版で書くジャンルの説明と時期・地域・種類（genre, description, era, region, kind。説明は Markdown。どれか1つでもあれば行がある。genre は `track_data.genres` に書いたままの名前） |

ジャンル名（`track_data.genres` のカンマ区切りの1つ1つ）に空白は使えない（`Baltimore Club` ではなく `BaltimoreClub`）。
カンマ・制御文字と、41文字以上の名前も使えない。TUI の TrackData のフォームでもブラウザ版でも、合わなければ保存しない（`models::check_genre_name`）。

スキーマは起動時に自動で作成・マイグレーションされる。

再生ログは別ファイルの `plays.db`（`play_log` テーブル）に置く。全期間の履歴は大きく、
SQL ダンプに毎回載ってしまうため。データダウンロードと ListenBrainz から作り直せるので、バックアップはしない。

`sync_rev` は変更の通し番号で、上の9テーブルに書き込むたびにトリガーで進む。TUI はこれが変わったら写しを取り直す。

## CLI

```bash
kpop-tui                          # TUI を起動
kpop-tui --export [dir]           # 全テーブルを CSV に書き出す（既定: backup/）
kpop-tui --import-credit  <csv>   # CSV から credit_data に取り込む
kpop-tui --import-track   <csv>   # track_data
kpop-tui --import-artist  <csv>   # artist_data
kpop-tui --import-writer  <csv>   # writer_data
kpop-tui --backfill-genius-ids    # 取り込み済みの作家に Genius artist ID を付け、同じ ID の名前を Aka に紐付ける
kpop-tui --import-spotify-history <dir>  # Spotify のデータダウンロードを再生回数に取り込む（再実行しても重複しない）
kpop-tui --sync-listenbrainz      # ListenBrainz の再生を取り込む（TUI 起動中は自動）
```

`--backfill-genius-ids` は、ID を記録するようになる前に取り込んだ曲のためのもの。
ID の無い名前を含む曲を Genius で引き直し、今のクレジットと名前を突き合わせる。
改名で名前が合わないときは、Genius の別名（Also known as）と、旧名のページ URL のリダイレクトで辿る
（ページの方は Cloudflare に弾かれている間は使えず、別名だけで照合する）。
1曲ごとに保存するので途中で止めても次回は続きから進む（全曲で数十分かかる）。
最後に、自動で紐付けた名前と、ID が付かなかった名前（WriterAka で手作業する対象）を一覧で出す。

`[server]` があるときは、書き込む CLI（`--import-*`、`--backfill-genius-ids`、`--sync-listenbrainz`）は
写しに書いても消えるので動かさない。サーバーで実行する:

```bash
ssh dynabook
KPOP_DATA_DIR=~/kpop-tui ~/kpop-tui/kpop-tui --backfill-genius-ids
```

## サーバー（dynabook）

DB（kpop.db・plays.db）は自宅の dynabook に置き、`kpop-web` が持つ。tailnet 内だけに公開する。

- **TUI:** 起動するとサーバーから変わった分を取り込み、以後1分ごとに見に行く。
  kpop.db は変更の通し番号が変わったら丸ごと（gzip で 1MB 弱）、plays.db は追記だけなので増えた行だけを取る。
  読むのはすべて手元の写しからなので、画面の動きは今までと変わらない。
- **書き込み:** まずサーバーへ送り、通ったら写しにも同じ書き込みをする。
- **サーバーに届かないとき:** ヘッダーに `Server: unreachable` が出る。写しを読むことはできるが、書き込みはエラーになる。
- **ListenBrainz・バックアップ:** サーバーが受け持つ（TUI を閉じている間も再生を取り込む）。

| サーバー上 | 中身 |
| --- | --- |
| `~/kpop-tui/` | `kpop-web`・`kpop-tui`（CLI 用）・`backup-data.sh`・`config.toml`・`kpop.db`・`plays.db` |
| `~/kpop-tui-data/` | SQL ダンプを push するリポジトリ |
| `kpop-web.service` | systemd user service。`127.0.0.1:8788` で待ち受ける |
| `kpop-backup.timer` | 1時間ごとに `backup-data.sh` を回す |
| `caddy.service` | systemd user service。`https://kpop.yoshu.닷넷/` の HTTPS を `127.0.0.1:8789` で受け、`127.0.0.1:8788` へ渡す |
| `~/.config/caddy/` | `Caddyfile`（`deploy/Caddyfile` の写し）・`cloudflare.env`（Cloudflare の API トークン） |
| `tailscale serve` | `https://dynabook.tail03bd8e.ts.net:8788` → `127.0.0.1:8788`（TUI の同期先） |
| `tailscale serve --tcp=443` | tailnet の 443 → `127.0.0.1:8789`（Caddy。TLS ごと素通し） |

入れ替えは開発機から:

```bash
./scripts/deploy.sh            # ビルドして送り、kpop.db を控えてから差し替える（応答が無ければ戻す）
```

初めて置くとき（一度だけ）:

1. サーバーで `mkdir ~/kpop-tui` し、`git clone git@github.com:shurto11/kpop-tui-data.git ~/kpop-tui-data`
   （コミットに使う `user.name` / `user.email` をそのリポジトリに設定しておく）。
2. 開発機の TUI を閉じてから、`kpop.db`・`plays.db` をサーバーの `~/kpop-tui/` に写す。
   `config.toml` も写し、`[web] token` を足す（`[server]` は書かない）。
3. `./scripts/deploy.sh` を実行し、サーバーで `tailscale serve --bg --https=8788 http://127.0.0.1:8788`。
4. 開発機の `config.toml` に `[server]` を足す。手元の kpop.db・plays.db はそのまま写しになる。

`https://kpop.yoshu.닷넷/`（= `kpop.yoshu.xn--t60b56a`）で開けるようにするとき（一度だけ）:

`kpop.yoshu.닷넷` は dynabook の tailnet IP を指すだけなので、名前は誰でも引けても、届くのは Tailscale につないだ端末だけ。
`tailscale serve` は `*.ts.net` の証明書しか持てないので、証明書は Caddy が Let's Encrypt から DNS-01 で取る。

1. Cloudflare で API トークンを作る。ゾーンポリシーは `Zone Read` と `DNS Write`、対象は `yoshu.닷넷` だけ、期限は付けない
   （Caddy が約60日ごとにこのトークンで証明書を更新する）。サーバーで `install -d -m 700 ~/.config/caddy` し、
   `vim ~/.config/caddy/cloudflare.env` で `CF_API_TOKEN=<トークン>` の1行を書いて `chmod 600`。
2. Cloudflare の DNS に `kpop` の A レコードを足す。値は dynabook の tailnet IP（`100.85.213.75`）、Proxy は切る（DNS only）。
3. caddy-dns/cloudflare 入りの Caddy を `~/.local/opt/caddy/caddy` に置く
   （`curl -L -o caddy 'https://caddyserver.com/api/download?os=linux&arch=amd64&p=github.com/caddy-dns/cloudflare'`）。
4. `deploy/Caddyfile` を `~/.config/caddy/Caddyfile` に、`deploy/caddy.service` を `~/.config/systemd/user/` に写し、
   `systemctl --user enable --now caddy`。
5. `tailscale serve --bg --tcp=443 tcp://127.0.0.1:8789`。

証明書を取ったあと、確認用の TXT レコード `_acme-challenge.kpop` が Cloudflare に残ることがある（Caddy が消し損ねる）。
残っていても害はないが、気になれば消してよい。

## バックアップ

`[server]` があるときは、サーバーの `kpop-backup.timer` が1時間ごとに `backup-data.sh` を回し、
kpop.db の SQL ダンプを `kpop-tui-data` にコミットして push する（変更があるときだけ）。TUI の終了時には何もしない。

`[server]` が無いときは、TUI を終了すると自動で次の2つが走る。

1. `backup/` に全テーブルの CSV を書き出す（`credit.csv` `track.csv` `artist.csv` `writer.csv` `writer_aka.csv`）。
2. `scripts/backup-data.sh` があれば実行し、`kpop.db` の SQL ダンプを
   隣のディレクトリの `kpop-tui-data` リポジトリにコミットして push する（変更があるときだけ）。

`backup-data.sh` の場所は環境変数で変えられる。

| 変数 | 既定値 |
| --- | --- |
| `KPOP_DB` | `<データディレクトリ>/kpop.db` |
| `KPOP_DATA_REPO` | `<データディレクトリの親>/kpop-tui-data` |

SQL ダンプからの復元:

```bash
python3 -c "import sqlite3; sqlite3.connect('kpop.db').executescript(open('kpop.sql').read())"
```

## ブラウザ版（kpop-web）

サーバーの `kpop-web` がブラウザ版も配る。tailnet 内の端末（スマホなど）から
`https://kpop.yoshu.닷넷/` を開くと、閲覧・検索できる。
サーバーの config.toml に `[web] edit_token` があれば、曲の画面で説明と Full Credits（Melon などから貼った詳しいクレジット）、
曲のジャンル、ジャンルの名前・説明（Markdown）・時期・地域・種類も書き込める（ほかの書き込みは TUI だけ）。
ジャンルのタグからは、そのジャンルの説明と曲の一覧のページに飛べる（View > Genre に一覧）。
`[translate] claude` もあれば、貼った説明をサーバーの Claude Code が日本語に訳し、原文と切り替えて読める。
ここで書いた説明・Full Credits・ジャンルの説明は TUI でも読める（[曲の説明・Full Credits（読むだけ）](#曲の説明full-credits読むだけ)・[View](#view)）。
`https://dynabook.tail03bd8e.ts.net:8788/` でも同じものが開ける。
再生回数（TrackData の Plays 列・曲検索の Plays 枠・WriterSearch の `plays` 行）と Ranking > Writer も TUI と同じように見られる。
Writer の画面では、作家の Instagram（Genius に登録があるもの）へのリンクと最近の投稿の埋め込みも見られる（ブラウザ版だけ）。

サーバーを使わずに手元の kpop.db を見るだけなら、開発機で次を実行する（`[web] token` が無ければ読み取り専用で開く）。

```bash
./scripts/kpop-web.sh          # 127.0.0.1:8787 で起動して tailscale serve
./scripts/kpop-web.sh --stop   # 公開を解除
```

画面・API の詳細は [web/README.md](web/README.md)。入力系（Input・AutoAdd・Quiz）は TUI 版のみ。

## 外部サービス

| サービス | 使い方 |
| --- | --- |
| Genius API | 曲を検索し、クレジット・アルバム・リリース日・作家の artist ID を取得（要アクセストークン） |
| songbpm.com | BPM・曲の長さ・Spotify URL の候補を取得 |
| Spotify Web API | お気に入り一覧の取得（AutoAdd）。トークンは spotatui のキャッシュを読むだけで、書き戻さない |
| Spotify oEmbed | ジャケット画像の URL を取得 |
| spotatui | 曲の再生・一時停止・シーク |

## ディレクトリ構成

```
src/
├── main.rs        bin: kpop-tui（起動、イベントループ、終了時バックアップ）
├── bin/web.rs     bin: kpop-web（axum サーバー + JSON API + TUI との同期）
├── lib.rs         TUI 版とブラウザ版で共有するライブラリ
├── translate.rs   曲の説明の日本語訳（Claude Code の claude -p を動かす）
├── markdown.rs    ブラウザ版のジャンルの説明（Markdown）を HTML にする（生の HTML・危ないリンクは落とす）
├── db/            SQLite の操作・マイグレーション・CSV 入出力
├── models/        データ構造と config
├── scraper/       Genius / songbpm / ジャケットの取得
├── spotify/       お気に入りの取得（spotatui のトークンを利用）
├── sync/          サーバーとの同期（書き込みの送信、写しの取り込み）
└── tui/
    ├── app.rs     画面と状態
    ├── input.rs   キー入力の処理
    ├── ui.rs      描画
    ├── markdown.rs ジャンルの説明（Markdown）を TUI の文字にする
    └── wrap.rs    文章の枠の折り返し（日本語・韓国語はどこでも、英語は単語で）
web/               ブラウザ版のフロントエンド（バイナリに埋め込み）
scripts/           サーバーへの入れ替え、ブラウザ版の起動、データのバックアップ
deploy/            サーバーの systemd unit（kpop-web、1時間ごとのバックアップ）
```
