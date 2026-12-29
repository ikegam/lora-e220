# 22 pipeattachのモデムを増やす: MODEM73とBluetooth

- 趣旨: 音のモデムとBluetoothを、pipeattachのモデムとして使えるようにする。どんな調整が要るかを測って決める
- 条件: 2026-12-29。lagerとsession、同じ部屋。pipeattachは 800031c (音の空中とBluetoothの測定は、前の版 ee21e08 と `socat`)
- モデム: [MODEM73](https://github.com/RFnexus/modem73) (af5babb)。OFDMを使う、音のソフトのモデム。TCPのポートでKISSを話す

## 音で、空中を通す (MODEM73)
[Dire Wolfでは通らなかった](21-dire-wolf.md)、スピーカーからマイクへの空中を、IPが通った。

| 変調 | `ping` (56バイト) | 分かったこと |
|---|---|---|
| BPSK 1/2、short | **4/4**、7.9〜8.3秒 | 両方向とも届いた |
| QPSK 1/2、自動 (short) | 0/5 | lagerからsessionは5個とも届いた。返りは復調できなかった |
| RDM-600 | 0/4 | lagerからsessionは届いた。返りは届かなかった |

信号対雑音比は、届いたもので2〜3dBだった。空中でのTCPは測れていない (試験プログラムの間違いで始まらず、音がうるさいので止めた)。

## TCPに要る調整 (MODEM73)
音を出さず、2つのMODEM73をソケットでつないで600バイトを送った。QAM16 short、`--no-csma`、MTU 250。([`modem73.tsv`](22-modems/modem73.tsv))

| pipeattach | 届いた回数 | 時間 | 送ったフレーム |
|---|---|---|---|
| `--modem modem73` | **4/4** | 29.1〜29.2秒 | 16 |
| `--modem kiss` (調整なし) | 0/4 | 90秒で打ち切り | 26 |

- E220と同じことが起きた。往復に4秒かかるのに、Linuxは1秒で再送する。写しがモデムの中に溜まり、まとめて出て、返事とぶつかる
- 効いたのも同じ調整だった。返事を待つことと、早すぎる再送を捨てること。E220用の部品をそのまま使った
- 雑音のない線で、4回は同じ条件を同時に動かしたもの。ばらつきは分からない
- 1フレームに入らないパケットは、モデムが断りなく後ろを切る。MTUを「payload − 6」以下にする
- モデム自身の、空きを待つ仕組み (CSMA) は3〜5秒かかった。2台だけなら切るほうが速い

## Bluetooth (RFCOMM)
ペアリングした2台を、Bluetoothのシリアル通信でつないだ。受ける側はpipeattach。([`bluetooth.tsv`](22-modems/bluetooth.tsv))

| 送る側 | `ping` | 600バイト | 100kB | 1MB |
|---|---|---|---|---|
| pipeattach | 20/20、平均40ミリ秒 | 10/10、0.1秒以下 | 5/5、1.5〜1.9秒 | 18.8秒 |
| 本家のtncattach | 20/20、平均40ミリ秒 | 10/10、0.1秒以下 | 5/5、1.8〜2.0秒 | 18.0秒 |

調整は要らなかった。この測定は `socat` で作ったシリアルポートを通した。そのあとpipeattachに `bluetooth:アドレス` を足し、`socat` なしで2台がつながることまで確かめた。その形でのIPはまだ。

## 再現
- [`silent.sh`](22-modems/silent.sh): 音を出さないMODEM73の試験。[`line.rb`](22-modems/line.rb) が、サウンドカードの代わりに無音も流し続ける
- [`air.sh`](22-modems/air.sh): スピーカーとマイク。大きな音が鳴る
- [`bluetooth.sh`](22-modems/bluetooth.sh): Bluetooth
