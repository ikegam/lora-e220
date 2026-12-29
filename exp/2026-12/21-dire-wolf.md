# 21 2種類目のモデム: Dire Wolf

- 趣旨: pipeattachを、E220ではないモデムでそのまま使えるか。本家の `tncattach` とつながるか
- モデム: [Dire Wolf](https://github.com/wb2osz/direwolf) (eda1383)。アマチュア無線で使われる、音でデータを送るソフトのモデム。擬似端末のシリアルポートでKISSを話す
- 条件: 2026-12-29。1台のPCの中に局を2つ作り、それぞれ別のネットワーク名前空間に置いた。音は、スピーカーにつながらない仮想の音声線 (PipeWire) で双方向に送った。MTU 256、TXDELAY 100ms
- pipeattachは ee21e08。既定の `--modem kiss` で、コードも設定も変えていない

## 結果
600バイトを送り、受けた側のSHA-256が返るまでの秒数。すべて成功した。([`result.tsv`](21-dire-wolf/result.tsv))

| 受ける側 | 送る側 | 速さ | 成功 | 時間 (中央値) |
|---|---|---|---|---|
| pipeattach | pipeattach | 9600bps | 14/14 | 2.7〜5.4秒 (3.7) |
| tncattach | pipeattach | 9600bps | 10/10 | 2.6〜4.8秒 (3.7) |
| pipeattach | tncattach | 9600bps | 10/10 | 2.5〜5.0秒 (3.4) |
| tncattach | tncattach | 9600bps | 5/5 | 2.5〜5.0秒 (3.4) |
| pipeattach | pipeattach | 1200bps | 6/6 | 12.9〜21.4秒 (12.9) |

`ping` (56バイト、1200bps) は6回中6回、平均2.3秒。

- **E220のために足した調整は、どれも要らなかった。** Dire Wolfは、パケットを自分でためて、相手の送信が終わるのを待ってから送る。E220でそれをしているのが、pipeattachの調整
- 本家の `tncattach` と、どちら向きでも通信できた
- 往復に1秒以上かかるので、TCPの早すぎる再送は起きる (1回の転送で0〜6個)。それでも届いた
- 経路に `initcwnd 1 cwnd lock 1 rto_min 5s` を付けると、かえって遅かった (9600bpsで5.3〜6.8秒、3回。1200bpsで17.1秒、1回)

## 言えないこと
- 音声線には雑音も損失もない。無線機をつないだ結果ではない
- シリアルポートは擬似端末で、本物のUARTではない
- 2局だけ。隠れた局や、3局目の送信は試していない

## やり方
```sh
DW=…/direwolf TNC=…/tncattach PA=…/pipeattach bash 21-dire-wolf/pair.sh a 9600 5 LIMIT=20 LEFT=tnc
```
`LEFT` は受ける側、`RIGHT` は送る側で、書かなければpipeattach。管理者権限は要らない。`tncattach` は待ち行列の長さを決めるのに本物の管理者権限が要るので、その呼び出しだけを [`txq.c`](21-dire-wolf/txq.c) で受け流す。`tncattach` のコードは変えていない。
