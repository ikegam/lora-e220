# E220-900T22S(JP) USBドングル 実験メモ

冬休みプロジェクト。目的: LoRaの特性を実測で知る。

## 機材
- USBドングル4台 (USB-UART: CH340)。技適つき、アンテナつき
- ファームウェア ver2.0 (レジスタ0x08 = 0x20、4台とも)
- 本体のラベル番号 = アドレス

## DIPスイッチ (ON=0, OFF=1)
| M1 | M0 | スイッチ | モード | できること |
|---|---|---|---|---|
| 0 | 0 | ON・ON | 0: 通常 | 送受信 |
| 0 | 1 | M1=ON, M0=OFF | 1: WOR送信 | 寝ている相手を起こして送る。受信は通常どおり |
| 1 | 0 | M1=OFF, M0=ON | 2: WOR受信 | 間欠受信。送信不可 |
| 1 | 1 | OFF・OFF | 3: 設定/スリープ | レジスタ読み書き (常に9600bps 8N1) |

- 実機で確認済み: OFF・OFFで設定モードになる。ON・ONでは設定コマンドに応答しない
- 基板の印字: スイッチ1 = M0、スイッチ2 = M1
- 未確認: モード1と2の動作
- 電源を入れたまま切り替えてよい。元の位置はON・ON
- レジスタの書き込みは設定モードでのみ可能

## 設定
レジスタ 0x00-0x05
- 元の設定 (4台共通): `00 00 70 01 0f 43` ([backup/](exp/2026-12/backup/) に保存)
- 実験用: `00 <番号> f0 21 00 c3`
  - UART 115200 / SF9 BW125 / 200バイト / 環境ノイズRSSI有効 / 13dBm / CH0 (920.6MHz) / RSSI付加 / 固定送信 / WOR 2000ms
- 暗号キー (0x06-07) は読み出せない。未変更 (0のまま)。4台とも同じでないと通じない
- 個体番号 (0xE0-0xEF、16バイト) は自由に使える。`e220 config PORT --tag 名前` で名札にできる

- 4台とも同じ (番号だけが違う)。Strict Mode: `0x09`=`6c`、`0x0A`=`60` (混んでいたら約100msで送信をやめる)

## 注意
- BW125でCH15以上 (923.5MHz以上) は1パケット32バイトまで、送信時間の10倍の休止。WOR不可
- CH0-14は200バイトまで、休止50ms
- 固定送信: 先頭3バイト = 宛先アドレス上位, 下位, チャンネル

- CH340のUSBパケットは32バイト。長さが32の倍数だと終わりの印が来ない。USBを直接扱う側は、1回32バイトで受ける ([13](exp/2026-12/13-ip-over-lora.md))
- 受信中に環境ノイズ (`C0 C1 C2 C3`) を問い合わせると、受信中のデータが失われる

## プログラム
使い分け: ソフトはRust (`e220/`)、処理のあるスクリプトはRuby (`*.rb`)、コマンドを並べるだけならシェルスクリプト。

### `e220` コマンド (Rust)
ドングルを使うものは、全部これに入っている。作り方と使い方は [e220/README.md](e220/README.md)、一覧は引数なしの `e220`。

| コマンド | 用途 | DIP |
|---|---|---|
| `e220 home --address 番号` | `lora0` の上で、文字メッセージを受け、預かり、記録する。1行打つと、最後にpingが来た相手に送る。pingと速度測定に答えるのは `e220 net` | ON・ON |
| `e220 listen PORT...` | 家側の聞き役。受けたものを記録するだけ | ON・ON |
| `e220 watch [ほかのPC...]` | 受信状況を1画面に表示。記録を読むだけで、ドングルには触らない。ほかのPCの `listen` の記録はsshで読む (`~/work/lora-e220` があること) | - |
| `e220 coap get\|post 相手/場所 [文字]` | `lora0` の相手にCoAPで1回だけ聞く、送る ([exp/14](exp/2026-12/14-coap.md)) | ON・ON |
| `e220 beacon send PORT --value 0〜15`、`e220 beacon listen PORT...` | 4ビットだけを遠くへ、一方通行で送り続ける、待ち受ける ([exp/15](exp/2026-12/15-one-way-beacon.md)) | ON・ON |
| `e220 net` | `lora0` を動かす。ふだんはサービスにしておく ([exp/13](exp/2026-12/13-ip-over-lora.md)) | ON・ON |
| `e220 info all` | つないだ全部の番号と設定を表示 | **OFF・OFF** |
| `e220 config all --standard` | つないだ全部に今の標準設定を書く。番号は変えない | **OFF・OFF** |
| `e220 config PORT --sf 7 --power 5` など | 指定した項目だけを変える | **OFF・OFF** |
| `e220 config scan --save backup` | 挿したドングルの設定を、順に保存する | **OFF・OFF** |

記録は `--logs` のフォルダに書く。省くと、今いるフォルダの `logs/` (あるときだけ) に書くので、このフォルダで実行する。

### map.rb
`ruby exp/2026-12/map.rb` のように実行する (Ruby 3.4で確認。Linux用。標準ライブラリと`stty`だけで動き、gemは不要)。引数は各ファイルの先頭に書いてある。
- `map.rb GPX TAB5_CSV [HOME_CSV] --home 緯度,経度 [--public]` 記録を地図にする。形式は [docs/log-format.md](docs/log-format.md)

### measure/
[`exp/2026-12/measure/`](exp/2026-12/measure/) にある。`exp/2026-12/` で `ruby measure/link_test.rb` のように実行する。

特性を測ったときのRubyスクリプト。実験の記録として残す。DIPはON・ON (`probe_lines.rb` だけOFF・OFF)。ドングルのポートを直接使うので、`lora0` や `e220 home` を止めてから動かす。
- `probe_lines.rb` DTR/RTSの配線確認 ([00](exp/2026-12/00-mode-control.md))
- `ident.rb` どのポートが何台目かを通信で調べる
- `link_test.rb` 2台の間の双方向の通信テスト ([01](exp/2026-12/01-speed.md))
- `interference.rb`、`overlap.rb` チャンネルずらしと混信 ([02](exp/2026-12/02-channel-offset.md)、[03](exp/2026-12/03-interference.md))
- `many_to_one.rb`、`relay.rb` 多対1と中継 ([04](exp/2026-12/04-many-to-one.md)、[05](exp/2026-12/05-relay.md))
- `airtime.rb`、`broadcast_burst.rb` 送信時間の内訳、一斉送信と連続送信 ([07](exp/2026-12/07-airtime-steps.md))
- `strict_test.rb`、`carrier_sense.rb`、`strict_matrix.rb` Strict Mode、空き確認、全組み合わせの確認 ([08](exp/2026-12/08-strict-mode.md))
- `back_to_back.rb` 続けて送るとき、次をいつ書き込めるか ([13](exp/2026-12/13-ip-over-lora.md))
- `bench.rb PORT 相手 [回数] [長さ...]` Tab5との速さ ([09](exp/2026-12/09-throughput.md))
- `wor.rb`、`sf_overlap.rb` 省電力受信と、違うSFの混信 ([10](exp/2026-12/10-wor.md)、[11](exp/2026-12/11-sf-overlap.md))

### 共通
- `exp/2026-12/lib/` measure/と地図が使う共通処理。`e220.rb` シリアル通信、`lora_packet.rb` と `strict_frame.rb` 電文、`range_log.rb` 記録の読み込み
- `make` で全部を作り、`make check` で全部をテストする (ドングルは不要)。各フォルダの `Makefile` を順に呼ぶので、`make -C e220 check` のように1つだけもできる。`make install` は、このPCにプログラムとサービスを入れて `lora0` を始め直す
- `exp/2026-12/test/` は、Rubyの電文とRustの `e220 ping`、`send` が話せることも確かめる

## 資料
- ver2.0データシート: https://dragon-torch.tech/wp-content/uploads/2024/11/DS241012JA_E220-900T22Xv2_Rev.1.0.2.pdf
- 正誤表: https://dragon-torch.tech/wp-content/uploads/2026/04/E220-900T22SJPR2_E220-900T22LJP_Datasheet-Firmware-ver.2.0-Rev.1.0.2-Errata.pdf

## 基板
![表: スイッチ1=M0、2=M1](exp/2026-12/photos/front-2.jpg)
![裏: CH340Cとはんだジャンパ J2/J3](exp/2026-12/photos/back-2.jpg)

ほかの写真: [表 (2台)](exp/2026-12/photos/front-1.jpg)、[裏 (2台)](exp/2026-12/photos/back-1.jpg)

- 製品: FLINT USB-E220-900T22S R3。USBチップはCH340C。https://flint.works/p/flint-lora-usb/
- はんだジャンパ (どちらもオープンのまま使う): J3 RTS(LoRa) = PCからLoRaの電源をON/OFF、J2 CTS(AUX) = PCからBusy状態を読む。M0/M1の制御用ではない
