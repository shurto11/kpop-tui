# kpop-tui

作詞・作曲・編曲などの**作家クレジット**を軸に、K-POP曲の自作データベースを管理するターミナルアプリ。
Genius からクレジットを、songbpm.com から BPM を取り込み、Writer ごとの曲数・順位・年別推移をテーブルで眺められる。

- Vim ライクなキー操作の TUI（ratatui + crossterm）
- データは SQLite（`kpop.db`）1ファイル
- Spotify のお気に入りから新しい曲をまとめて取り込む **AutoAdd**
- spotatui 経由で曲を再生しながら閲覧、イントロ当ての **Quiz**
- 曲ごとの**再生回数**（過去分は Spotify のデータダウンロード、以降は ListenBrainz）
- 同じ DB を読み取り専用で開くブラウザ版 `kpop-web`（[web/README.md](web/README.md)）

## 必要なもの

| 用途 | 必要なもの |
| --- | --- |
| ビルド | Rust（edition 2021） |
| AutoAdd・再生・Quiz | [spotatui](https://github.com/LargeModGames/spotatui)（認証済みであること） |
| 終了時の SQL ダンプ push | `python3`、`git`、データ用リポジトリ `kpop-tui-data` |
| 再生回数 | Spotify と連携した ListenBrainz アカウント（YouTube は Web Scrobbler から）、Spotify の拡張ストリーミング再生履歴 |
| ブラウザ版の公開 | Tailscale |

spotatui が無くても、手動入力・検索・閲覧は使える。

## インストール

```bash
git clone git@github.com:shurto11/kpop-tui.git ~/ssd/tui/kpop-tui
cd ~/ssd/tui/kpop-tui
cargo install --path .     # kpop-tui と kpop-web が ~/.cargo/bin に入る
kpop-tui
```

### データの置き場所

データディレクトリは `~/ssd/tui/kpop-tui/` に固定されている（`src/main.rs` と `src/bin/web.rs` の `get_data_dir()`）。
どこから起動しても、以下はこのディレクトリから読み書きされる。

```
~/ssd/tui/kpop-tui/
├── config.toml              設定（初回起動時にデフォルト値で自動生成）
├── kpop.db                  SQLite データベース
├── plays.db                 再生ログ（再生回数用。バックアップしない）
├── backup/                  終了時に書き出される CSV
└── scripts/backup-data.sh   終了時に実行される SQL ダンプ push
```

別の場所で使う場合は `get_data_dir()` を書き換える。

## 設定（config.toml）

```toml
[genius]
access_token = "..." # Genius 公式 API の Client Access Token

[database]
path = "kpop.db"     # データディレクトリからの相対パス

[listenbrainz]       # 無ければ再生回数の同期をしない
user = "..."         # ListenBrainz のユーザー名（公開 API なのでトークンは要らない）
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
| ArtistData | `v` ビジュアルモード（`j`/`k` で並べ替え、`d` 削除）、`e` 編集、`u` / `Ctrl+r` 元に戻す / やり直す |
| WriterData | `l` 曲一覧、`e` 編集 |
| Ranking > Writer | `Tab` 曲数 ⇄ 再生回数、`r` / `R` Role の絞り込み（全 Role → lyricist → composer → arranger → writer）、`l` / `Enter` 作家へ、`c` その作家のいちばん再生した曲を再生 |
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
| それ以降 | ListenBrainz（Spotify 連携と、YouTube を送る Web Scrobbler） | TUI 起動中に1分ごと（`--sync-listenbrainz` でも可） |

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

スキーマは起動時に自動で作成・マイグレーションされる。

再生ログは別ファイルの `plays.db`（`play_log` テーブル）に置く。全期間の履歴は大きく、
終了時の SQL ダンプに毎回載ってしまうため。データダウンロードと ListenBrainz から作り直せるので、バックアップはしない。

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
TUI を閉じてから実行すること。

## バックアップ

TUI を終了すると、自動で次の2つが走る。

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

TUI と同じ `kpop.db` を読み取り専用で開き、スマホなどから閲覧・検索できる。
Tailscale で tailnet 内だけに公開する。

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
├── bin/web.rs     bin: kpop-web（axum サーバー + JSON API）
├── lib.rs         TUI 版とブラウザ版で共有するライブラリ
├── db/            SQLite の操作・マイグレーション・CSV 入出力
├── models/        データ構造と config
├── scraper/       Genius / songbpm / ジャケットの取得
├── spotify/       お気に入りの取得（spotatui のトークンを利用）
└── tui/
    ├── app.rs     画面と状態
    ├── input.rs   キー入力の処理
    └── ui.rs      描画
web/               ブラウザ版のフロントエンド（バイナリに埋め込み）
scripts/           ブラウザ版の起動、データのバックアップ
```
