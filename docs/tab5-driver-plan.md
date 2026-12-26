# Tab5でLoRaの距離試験をする: 実装計画

- 目的: M5Stack Tab5 (ESP32-P4) のUSB-AにLoRaドングル (FLINT USB-E220-900T22S R3、CH340C、`1a86:7523`) を挿し、持ち歩き側にする。スマホにはドングルをつながない
- Tab5 (Rust): 数秒ごとに番号つきPINGを送り、OK / 不達と両方向のRSSIを大きく表示して、microSDに記録する。屋外ではバッテリーで動かし、Wi-Fiは使わない
- 家のPC (Ruby): PINGを受けたら、受信したRSSIを入れてPONGを返す
- 日付: 2026-12-26 / 状態: 計画。Tab5とドングルをつないだ確認はまだ (**未確認**)

## 結論
1. ドライバは公式の `espressif/usb_host_ch34x_vcp` 2.2.1 を使う。C APIがあり、C++は不要。Rustとの間に小さなCのshimを置く
2. 位置は、AndroidスマホでGPXを記録し、後からRubyで時刻をもとに結合する
3. 時計は、家のPONGに入れた時刻で合わせ、Tab5のRTCにも保存する
4. 最初の目標は「ドングルを認識し、家からの1パケットをログに出す」だけにする

## 調べてわかったこと
### CH340ドライバ
- 最小のCプログラム (open → 115200 8N1 → 送信) が、IDF v5.5.1、P4 rev3未満の設定でビルドとリンクまで通った。実機では動かしていない
- PID 0x7523は登録済み。C APIは2.1.0から。通信部分は `usb_host_cdc_acm` 2.5.0 (IDF 5.0以上、ESP32-P4対応)
- IDF 5.5では内蔵の `usb` が使われる。別配布の `espressif/usb` 1.5以降は5.5.3以上が必要なので、足さない
- ホストはFull Speedにも対応するので、CH340を直接挿せる。**ハブは使わない**。High Speedのホストに付けたハブの先では、Full Speedの機器が動かない
- ベンダーリクエストの自作は、公式ドライバが内部で行うことの作り直しになる。動かないときの予備にする
- Tab5とCH340の組み合わせの動作例は見つからなかった (**未確認**)

### USB-Aの電源とポート
| 項目 | 内容 |
|---|---|
| 5Vの制御 | IOエキスパンダ PI4IOE5V6408、I2C `0x44` (SDA 31 / SCL 32) の **P3** (USB5V_EN)、Highでオン |
| 書くレジスタ | 方向 `0x03` bit3=1、出力 `0x05` bit3=1、High-Z `0x07` bit3=0 |
| 電源スイッチ | MT9700、設定抵抗5.1kΩ。上限は約1.3Aの見込み (**未確認**: データシートで計算式を見ていない) |
| USB-A | P4の49/50番ピン = USB2_OTG (High Speed)。`usb_host_install` の既定のコントローラ |
| USB-C | GPIO24/25 = USB-Serial-JTAG側 |

- M5StackのBSP、公式ドキュメント、回路図で、P3がUSB-Aの5Vを制御することを確認した
- USB-AとUSB-Cはコントローラが別なので、書き込みとログはUSB-Cのまま使える設計。ただし別の開発者のサンプルに、`idf.py monitor` の接続中、USB-Aの機器の認識が止まることがあったと書かれている (原因不明)
- `mym5stack` の `tab5_wifi_power()` は、`0x44` をリセットしてからP3もHighにする。LoRaの開始後に呼ぶと、5Vが一瞬切れるおそれがある

## 位置と時計
Tab5にGPSは内蔵されていない (公式の仕様、回路図、ブロック図のどれにも記載がない)。Androidの既存アプリでGPXを記録し、CSVとGPXをRubyで結合する。GPXの時刻はUTCなので、CSVもUTCのUNIX時刻にし、前後の点の間を補間する。

- 出発前: 家で一度PONGを受け、Tab5の時計とRTC (RX8130CE、I2C `0x32`) を合わせる。Wi-Fiは不要。家のPCはNTPで合っていることが前提
- 起動時: RTCから時刻を読む。外で再起動しても続けられる。RTCには70mFの予備電源がある。本体の電源を切って何時間もつかは**未確認**
- 予備の方法: 家のWi-FiでNTPから合わせる。Wi-Fiの起動は上の5Vの問題があるので、LoRaの開始前に行い、終わったら止める

| 原因 | 時刻の誤差 | 歩いたとき (秒速1.4m) |
|---|---|---|
| PONGの遅れ (往復の半分を補正) | 0.5秒以下の見込み | 0.7m以下 |
| RTCへの保存 (1秒単位) | 最大1秒 | 1.4m |
| RTCのずれ (常温で最大28ppm) | 3時間で約0.3秒 | 約0.4m |
| 合わせ忘れ | 例: 1分 | 84m |

合わせてあれば誤差は数m以下で、距離試験には十分。画面に「時刻合わせ済み」を出し、合わせ忘れを防ぐ。

## 構成
```
E220ドングル ─USB-A─ CH34x/CDC-ACMドライバ ─ Cのshim ─ lora_range.rs ─ 画面 / microSD
                                                       └ common/src/lora/ (PCでテスト)
```
`mym5stack` に、新しいバイナリ `boards/tab5/src/bin/lora_range.rs` として追加する (`make fwup BOARD=tab5 APP=lora_range`)。

### Cのshim (`boards/tab5/components/tab5_lora_serial/`)
```c
esp_err_t tab5_usb5v(bool on);               // 0x44のP3だけを読んで書き換える
esp_err_t lora_serial_start(uint32_t baud);  // 5V、USBホスト、接続待ちタスクを開始
bool      lora_serial_connected(void);
int       lora_serial_read(uint8_t *buf, size_t cap, uint32_t timeout_ms);  // 0=時間切れ、負=切断など
esp_err_t lora_serial_write(const uint8_t *buf, size_t len, uint32_t timeout_ms);
```
- 受信コールバックはStreamBufferに入れるだけ。切断後のcloseと再openは、接続待ちタスクが行う
- `0x44` のハンドルと初期化 (1回だけ) は `tab5_wifi_power` と共有する

### `common/src/lora/` に置くもの (`make test` で確認)
- `e220.rs`: 送信ヘッダー3バイト (宛先上位、下位、チャンネル) とRSSIの変換 (`値 - 256` dBm)
- `frame.rs`: UARTのバイト列からの切り出し。長さも区切りも付かないため、固定長とCRCで探す
- `range.rs`: PINGの間隔、時間切れ、遅れて届いたPONG、集計、時刻の補正。現在時刻は引数で渡す
- `log.rs`: CSVの行

パケット案 (16バイト固定。受信時は末尾にRSSIが1バイト付く):
`magic 2 | 版と種類 1 | 送信元 1 | 宛先 1 | 連番 2 | UNIX時刻 4 | RSSI 1 | 家が受けた累計 2 | CRC16 2`

- PONGはPINGと同じ連番で返す。SF9では片道約0.4秒、往復約0.8秒の見込み (実験01から計算)。まず3秒間隔、2秒で不達とする
- 不達のとき、行きと帰りのどちらで消えたかは、次に届いた「累計」か、家の記録との照合でわかる

CSV案: `unix_ms,time_synced,seq,result,rssi_tab5_dbm,rssi_home_dbm,rtt_ms,home_count`

## 手順
| 段階 | やること | できたと言える確認 |
|---|---|---|
| **1** | shimと受信だけ。画面、microSD、返信はなし | ログに `1a86:7523` と、家のPCがRubyで送った1パケットの中身とRSSIが出る |
| 2 | 接続の安定 | 10回抜き挿しして毎回再接続する。50バイト100個の中身が全部一致する |
| 3 | `common/src/lora/` とテスト | `make test` が通る。途中で切れた、つながった、壊れたデータを含む |
| 4 | 家のPONG係 (Ruby) とTab5のPING | 机の上で100往復し、両側の連番とRSSIが一致する |
| 5 | 時計とRTC | 時計を合わせて電源を入れ直し、PCとの差が2秒以内 |
| 6 | 画面とmicroSD | 記録中に電源を切っても、最後の数行以外のCSVが読める |
| 7 | GPXとの結合 (Ruby) | 近所を10分歩き、各PINGに位置が付く。目印の場所とも合う |
| 8 | バッテリーで1時間の試運転、その後に距離試験 | 再起動も切断もなく、地図にRSSIと不達を出せる |

## リスクと未確認
1. **CH340がTab5で認識され、通信できるか** (最大)。公式ドライバの説明に「限定的な実装」とあるので、段階1で最初に確かめる。だめなら `cdc_acm_host_send_custom_request` で初期化を足す
2. ログのモニター接続中に認識が止まる可能性。モニターなし、挿し直しでも試す
3. 送信時の5Vの電圧低下と、バッテリーの持ち (M5Stackの公称は約6時間。画面とLoRaを使う条件では**未確認**)
4. Tab5本体の雑音による受信感度の低下。環境ノイズの問い合わせは受信中のデータを消すため、PONG待ちの間は行わない
5. DIPはON・ON (通常モード) で使う。通常モードではレジスタを書けないので、設定は先にPCで済ませる

## 資料
- CH34xドライバ: https://components.espressif.com/components/espressif/usb_host_ch34x_vcp / [ソース](https://github.com/espressif/esp-usb/tree/master/host/class/cdc/usb_host_ch34x_vcp)
- CDC-ACMドライバ: https://components.espressif.com/components/espressif/usb_host_cdc_acm
- USBホスト (IDF v5.5.1、P4): https://docs.espressif.com/projects/esp-idf/en/v5.5.1/esp32p4/api-reference/peripherals/usb_host.html
- Tab5: https://docs.m5stack.com/en/core/Tab5 / [回路図](https://m5stack-doc.oss-cn-shenzhen.aliyuncs.com/1132/Tab5_Schematics_PDF.pdf) / [RTC](https://m5stack-doc.oss-cn-shenzhen.aliyuncs.com/1132/RX8130CE_cn.pdf)
- M5Stack BSP (`platforms/tab5/components/m5stack_tab5/m5stack_tab5.c`) とRTCの例: https://github.com/m5stack/M5Tab5-UserDemo
- Tab5のUSBホスト例 (espp): https://components.espressif.com/components/espp/usb_host/versions/1.4.4/examples/tab5_example
