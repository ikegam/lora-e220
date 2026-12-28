# pipeattach
シリアルにつながる無線を、Linuxの普通のネットワークインターフェースにする。枯れた技術 (tncattachのKISS、TUN、NetworkManager、systemd) をそのままつなぎ、つなぎきれない所の調整代だけを足す。

- KISSとシリアルは [tncattach](https://github.com/markqvist/tncattach) のコードを1文字も変えずに使う (`tncattach/`、submodule)。電波に出る形も同じ
- 外側はRust (`src/main.rs`)。インターフェースは利用者の持ち物として先に作っておくので、sudoは要らない

```sh
git submodule update --init pipeattach/tncattach
cd pipeattach && cargo build --release
target/release/pipeattach /dev/ttyUSB0 lora0 --prefix ffff00 --wait 2400
```

足した調整代は、実機で困ったものだけ:

| | 何のためか |
|---|---|
| `--prefix HEX` | モデムが各パケットの前に求めるバイト。E220の固定送信モードなら、宛先 (`ffff` は全員) とチャンネル |
| `--wait ミリ秒` | 書いたら、何か届くか、この時間がたつまで次を書かない。書くと受信を失うモデムのため |
| マルチキャストを捨てる | mDNSだけで回線が埋まるため。IPv6は `--ipv6` を付けたときだけ通す |

`--prefix` を使うE220と本家のtncattachは、相手のE220が透過モードでないと話せない。

## 実機で分かっていること (2026-12-28)
E220 2台、同じ部屋、SF9/125kHz、固定送信モード。TCPは600バイトを送り、7バイトの返事を受けるまで (MSS 130)。試行は少なく、結論ではない。

| | 接続 | 完了 | 再送 |
|---|---|---|---|
| ping (84バイト)、調整代なし | | 8/8、平均1.67秒 | |
| TCP、調整代なし | 6.7秒 | 53.5秒 | 984バイト |
| TCP、`--wait 2400` だけ | 記録なし | 45秒で終わらず | |
| TCP、`--wait 2400` とマルチキャストを捨てる | 1.4秒 | 35.8秒、39.0秒 | 1072、836バイト |

- 「受信の途中で書き込むと受信を失う」は、偽のモデムで実機に近い結果になったことからの推測で、直接はまだ測っていない
- データを送る間の再送は、まだ多い。原因は調べていない
