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
| 1 | 0 | M1=OFF, M0=ON | 2: WOR受信 | ほぼ寝ていて、ときどき電波を確認する。送信はできない |
| 1 | 1 | OFF・OFF | 3: 設定／スリープ | 設定を読み書きする。無線は止まる |

- 実機で確認済み: OFF・OFFで設定モードになる。ON・ONでは設定コマンドに応答しない
- 基板の印字: スイッチ1 = M0、スイッチ2 = M1
- 未確認: モード1と2の動作
- 電源を入れたまま切り替えてよい。元の位置はON・ON
- レジスタの書き込みは設定モードでのみ可能

## 設定
レジスタ 0x00-0x05
- 元の設定 (4台共通): `00 00 70 01 0f 43` (backup/ に保存)
- 実験用: `00 <番号> f0 21 00 c3`
  - UART 115200 / SF9 BW125 / 200バイト / 環境ノイズRSSI有効 / 13dBm / CH0 (920.6MHz) / RSSI付加 / 固定送信 / WOR 2000ms
- 暗号キー (0x06-07) は読み出せない。未変更

| 番号 | 実験用設定 |
|---|---|
| 1 | SF7 (`e8`) |
| 2 | SF7 (`e8`) |
| 3 | SF7 (`e8`) |
| 4 | SF7 (`e8`) |

## 注意
- BW125でCH15以上 (923.5MHz以上) は1パケット32バイトまで、送信時間の10倍の休止。WOR不可
- CH0-14は200バイトまで、休止50ms
- 固定送信: 先頭3バイト = 宛先アドレス上位, 下位, チャンネル

- 受信中に環境ノイズ (`C0 C1 C2 C3`) を問い合わせると、受信中のデータが失われる

## スクリプト
実行: `ruby <名前>` (Ruby 3.4で確認。Linux用。標準ライブラリと`stty`だけで動き、gemは不要)
- `who.rb` つながっているドングルの番号と設定を表示 (設定モード)
- `configure.rb PORT 番号 [REG0] [CH]` 実験用設定を書き込む (設定モード)
- `link_test.rb PORT_A 番号A PORT_B 番号B [回数] [バイト数]` 双方向の通信テスト (通常モード)
- `interference.rb jam|offset 送信PORT 受信PORT 受信番号 [じゃま役PORT]` 混信とチャンネルずらし (通常モード)
- `overlap.rb 送信PORT 受信PORT 受信番号 じゃま役PORT` 電波が本当に重なるタイミングを探す (通常モード)
- `ident.rb` どのポートが何台目かを通信で調べる (通常モード)
- `many_to_one.rb`、`relay.rb` 多対1と中継 (通常モード)
- `airtime.rb`、`broadcast_burst.rb` 送信時間の内訳、一斉送信と連続送信 (通常モード)
- `home.rb PORT 番号` 距離試験の家側。pingに自動で返事をする。文字メッセージも受け、1行打つと最後に受信した相手に送る。Tab5の速度測定にも答える
- `map.rb GPX TAB5_CSV [HOME_CSV] --home 緯度,経度 [--public]` 記録を地図にする。形式は [docs/log-format.md](docs/log-format.md)
- `ruby test/run.rb` テスト
- `strict.rb PORT on|off` Strict Modeの切り替え (設定モード)、`strict_test.rb`、`carrier_sense.rb` (通常モード)。[08](exp/08-strict-mode.md) の注意を読むこと
- `config_all.rb` つないだ全部に今の標準設定を書く (設定モード)、`strict_matrix.rb` 全組み合わせの確認、`listen.rb PORT...` 家側の聞き役 (通常モード)
- `e220/` RustのドライバとCLI。LinuxとTab5で共用
- `watch.rb [ほかのPC...]` 受信状況を1画面に表示 (記録を読むだけ)
- `bench.rb PORT 相手 [回数] [長さ...]` Tab5との速さを測る (通常モード、`home.rb`を止めてから)
- `wor.rb`、`sf_overlap.rb`、`radio_config.rb` 省電力受信と、違うSFの混信。手順は [10](exp/10-wor.md) と [11](exp/11-sf-overlap.md)
- `probe_lines.rb` DTR/RTSの配線確認 (設定モード)
- `scan_all.rb`, `wait_config.rb` 最初のバックアップに使ったもの
- `lib/e220.rb` シリアル通信とE220の共通処理。`lib/lora_packet.rb` 電文、`lib/lora_chat.rb` メッセージの再送と重複の判定

## 資料
- ver2.0データシート: https://dragon-torch.tech/wp-content/uploads/2024/11/DS241012JA_E220-900T22Xv2_Rev.1.0.2.pdf
- 正誤表: https://dragon-torch.tech/wp-content/uploads/2026/04/E220-900T22SJPR2_E220-900T22LJP_Datasheet-Firmware-ver.2.0-Rev.1.0.2-Errata.pdf

## 基板
![表: スイッチ1=M0、2=M1](photos/front-2.jpg)
![裏: CH340Cとはんだジャンパ J2/J3](photos/back-2.jpg)

ほかの写真: [表 (2台)](photos/front-1.jpg)、[裏 (2台)](photos/back-1.jpg)

- 製品: FLINT USB-E220-900T22S R3。USBチップはCH340C。https://flint.works/p/flint-lora-usb/
- はんだジャンパ (どちらもオープンのまま使う): J3 RTS(LoRa) = PCからLoRaの電源をON/OFF、J2 CTS(AUX) = PCからBusy状態を読む。M0/M1の制御用ではない
