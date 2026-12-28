# 距離試験の記録の形式

Tab5とPCがそれぞれCSVを書き、[`map.rb`](../exp/2026-12/map.rb) がGPXと時刻で結合する。電文の形式は [protocol.md](protocol.md)。

## 共通
- UTF-8、カンマ区切り、1行目は列名。引用符は使わない。値がないときは空にする
- 時刻 `unix_ms` は、UTCのUNIX時刻をミリ秒で表した整数
- RSSIはdBmの整数 (例: `-97`)。電文の1バイト値のままにしない
- 列数が合わない行は、書きかけとみなして読み飛ばす。途中に列名の行があってもよい
- 列は名前で探す。順番の変更と列の追加はしてよい

## 持ち歩き側 (Tab5がmicroSDに書く)
```
unix_ms,time_synced,seq,result,rssi_tab5_dbm,rssi_home_dbm,rtt_ms,home_count
1767225600000,1,41,ok,-92,-95,812,40
1767225605000,1,42,lost,,,,
```
| 列 | 内容 | `map.rb` での扱い |
|---|---|---|
| `unix_ms` | **pingを送った**時刻。返事が来た時刻ではない | 必須 |
| `time_synced` | 時計を合わせてあれば `1`、まだなら `0` | 必須。`0` の行は使わない (`--offset` を指定したときは使う) |
| `seq` | pingの連番 (0〜65535) | 必須 |
| `result` | 返事が来たら `ok`、来なければ `lost`。混雑のためモデムが送信をやめたら `busy` (`map.rb` は数えない) | 必須 |
| `rssi_tab5_dbm` | 返事をTab5が受けた強さ | 列は必須。`lost` なら空 |
| `rssi_home_dbm` | pingを家が受けた強さ (pongに入っている値) | 列は必須。`lost` か、値が「なし」なら空 |
| `rtt_ms` | 送ってから返事が来るまで | 使わない |
| `home_count` | pongに入っている、家が受けた累計 | 使わない |

- ping 1つにつき1行。返事が来たときか、次のpingを送る直前に書く
- 送るたびに書き足し、すぐmicroSDに反映する。電源が切れても、失うのは最後の行だけになる

### メッセージの記録
文字メッセージは、別のファイル `notes-NNNN.csv` に書く。番号は同じ起動の `lora-NNNN.csv` と同じ。最初のメッセージのときに作る。`map.rb` は読まない。
```
unix_ms,time_synced,direction,text
1767225600000,1,sent,"公園の入口, 北側"
1767225630000,1,received,"おかえり"
```
| 列 | 内容 |
|---|---|
| `unix_ms` | Enterを押した時刻、または受けた時刻。届いた時刻ではない |
| `time_synced` | 上の表と同じ |
| `direction` | Tab5から送ったものは `sent`、受けたものは `received` |
| `text` | 本文。**必ず `"` で囲み**、中の `"` は `""` と書く。このファイルだけの例外 |

届かなかったメッセージも書く。圏外でも場所のメモとして使える。再送や重複では行を増やさない。

### 速度測定の記録
速度測定1回につき1行を、別のファイル `bench-NNNN.csv` に書く。番号は `lora-NNNN.csv` と同じ。最初の測定のときに作る。`map.rb` は読まない。
```
unix_ms,time_synced,result,size,sent,ok,bps_one_way,bps_total,rssi_tab5_dbm,rtt_ms,elapsed_ms
1767225600000,1,done,197,6,6,521,1042,-92,3024,18144
```
| 列 | 内容 |
|---|---|
| `unix_ms`, `time_synced` | 最初のパケットを送った時刻 / 上の表と同じ |
| `result` | 最後まで測ったら `done`、途中でやめたら `cancelled`、ドングルが外れたなどの失敗は `failed` |
| `size` | 1個のバイト数 |
| `sent`, `ok` | 結果の出た往復の数、戻った数。途中でやめた往復は数えない |
| `bps_one_way`, `bps_total` | 片道と、両方向の合計。計算は [protocol.md](protocol.md#速度測定) |
| `rssi_tab5_dbm`, `rtt_ms` | 戻ったパケットの強さと往復時間の中央値。なければ空 |
| `elapsed_ms` | bpsの計算に使った時間 |

### ビーコンを聞いた記録
「ビーコン」の画面で聞いている間は、別のファイル `beacon-NNNN.csv` に書く。番号は `lora-NNNN.csv` と同じで、電源を入れ直すと次の番号になる。`map.rb` は読まない。
```
unix_ms,time_synced,event,seq,value,rssi_dbm,detail
1767225600000,1,start,,,,
1767225602000,1,beacon,32899,9,-138,
1767225660000,1,alive,,,,1
```
| `event` | 意味 |
|---|---|
| `start` / `stop` | 聞き始めた / やめた。電源が切れたときや再起動では `stop` がなく、次のファイルが `start` で始まる |
| `connect` / `disconnect` | ドングルが使えるようになった / 外れた |
| `beacon` | ビーコンを受けた。`detail` が `udp` なら、`pipeattach` が送ったUDPのビーコンで、`seq` は送った時刻 (unix秒) の下16ビット |
| `other` | ほかの電波。`detail` は16進 |
| `alive` | ドングルがつながったまま聞いている。1分ごとで、`detail` は受けたビーコンの数。**この行がある時間だけを、聞いていた時間とみなす** |

`time_synced` が `0` でも、`seq` を家の `beacon-send-*.tsv` と突き合わせれば、送った時刻が分かる。

## 家側 (`e220 home` が `logs/home-YYYYMMDD.csv` に書く)
```
unix_ms,event,from,seq,rssi_home_dbm,home_count
1767225600400,ping,3,41,-95,40
```
| `event` | 意味 |
|---|---|
| `ping` | 自分あてのpingを受けた |
| `text` / `text_again` | メッセージを初めて受けた / 同じものをもう一度受けた |
| `text_sent` | メッセージを送った。再送のたびに1行 |
| `text_wait` | 返事がないので預かった。相手が聞こえたら送る |
| `text_ok` / `text_lost` | 送ったメッセージが届いた / 相手に断られた |
| `bench` | 速度測定に答えた。1回につき、終わったときに1行。`seq` は受けたLBEとLBSの数、`rssi_home_dbm` はその中央値 |
| `start` / `stop` / `connect` / `disconnect` | 開始、終了、`lora0` につながった、`lora0` が止まった |

古い記録には、`pong` (返事を渡した)、`other` (自分あてでない)、`data` (ほかのデータ)、`busy` (混雑でやめた) もある。

メッセージの本文はこのCSVには書かず、`logs/messages-YYYYMMDD.tsv` (unix_ms、向き `in`/`out`/`lost`、相手、RSSI、本文) に残す。`text_sent` と `text_lost` の `from` は相手。CoAPで受けたものにはRSSIがない。

ほかに2つのファイルを置く。どちらも本文が入るので公開しない。`logs/outbox.tsv` は預かっているメッセージ (番号、宛先、書いた時刻、本文)、`logs/inbox.tsv` は重複を見分けるための受信ずみの記録 (送信元、番号、連番、本文)。Tab5のmicroSDにも `outbox.txt` と `seen.txt` がある。

`e220 listen` は `logs/listen-YYYYMMDD.csv` に書く。列は `unix_ms,port,kind,from,to,seq,rssi_dbm`。`kind` は `ping`、`pong`、`text`、`text_ack`。正しい電文だけで、本文は書かない。

`map.rb` に渡すと、`lost` のうち家に届いていたものを「行きだけ届いた」に分ける。連番が同じで、時刻の差が10秒以内の行を同じpingとみなす。

## ビーコン (`e220 beacon` が書く)
タブ区切り。`map.rb` は読まない。`time` は見やすくするための現地時刻。

- `beacon-send-YYYYMMDD.tsv`: `unix_ms time event seq value`。`event` は `sent`、`busy` (混雑で送らなかった)、`unknown` (モデムの返事がない)、`refused`、`start`、`stop`、`connect`、`disconnect`
- `beacon-listen-YYYYMMDD.tsv`: `unix_ms time port event seq value rssi_dbm noise_dbm place detail`。`event` は `beacon`、`other` (ほかの自分たちの電波)、`unreadable` (`detail` に16進)、`noise`、`place` (場所を変えた)、`start`、`stop`、`connect`、`disconnect`。2つのドングルが同じ電波を受けたら2行になる

## 地図を作る
```
ruby exp/2026-12/map.rb 記録.gpx tab5.csv logs/home-20260101.csv --home 緯度,経度
ruby exp/2026-12/map.rb 記録.gpx tab5.csv logs/home-20260101.csv --home 緯度,経度 --public
```
- 家の位置は、`logs/home.txt` に `緯度,経度` と書いておけば `--home` を省ける
- 位置は前後のGPXの点から補間する。点の間が30秒を超える区間は使わない。GPXアプリは、止まっている間も数秒ごとに記録する設定にする
- Tab5の時計がずれていたら、`--offset 秒` で足す

### 共有用 (`--public`)
- 家から半径500m (`--radius` で変更) 以内の点は必ず除く。家の位置、軌跡、時刻、連番も入れない
- 家を中心に消すと、残った点の形から家の位置がわかる。そのため、家から最大500mずらした基準点を中心に、その2倍の1000mを消す。距離も基準点から測るので、最大500mの誤差がある
- ずらし方は `logs/public-secret` で決まる。**このファイルは消さず、公開もしない**。変わると、複数の地図を重ねて家を絞り込めるようになる
- 残る限界: 家が基準点から500m以内にあることはわかる。通った道の向きや電波の強さから、さらに推測される可能性もある。人の少ない場所では `--radius` を大きくする。公開する前に、必ず地図を目で確認する
