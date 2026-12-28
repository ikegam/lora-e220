# e220

LoRaモデム E220-900T22S(JP) (ファームウェア ver2.0) のRustドライバ。同じソースがLinuxと、ESP-IDFのstd環境 (M5Stack Tab5など) で動く。

- `no_std` + `alloc`。通信、待ち時間、時計は呼ぶ側が渡す
- 設定の読み書き、送受信、Strict Mode、送信時間の計算
- [距離試験とメッセージの電文](../spec/protocol.md) (`e220::protocol`)
- Linuxのシリアルポートとコマンド `e220` (フィーチャー `linux`、既定で有効。依存は`libc`だけ)

通常モードの送受信は実機で使っている ([13](../exp/2026-12/13-ip-over-lora.md)、[14](../exp/2026-12/14-coap.md))。**`config` での書き込みは、実機ではまだ試していない。** 確認したのは、擬似端末につないだ偽のモデムとのやり取りまで。

## コマンド
```sh
cargo build --release
install -Dm755 target/release/e220 ~/.local/bin/e220

# 設定モード (DIP OFF・OFF)
e220 info all
e220 config all --standard
e220 config /dev/ttyUSB0 --address 4 --sf 9 --bw 125 --strict on --dry-run
e220 config /dev/ttyUSB0 --key 12ab --tag lager-1
e220 config scan --save ../backup

# 通常モード (DIP ON・ON)
e220 listen /dev/ttyUSB0 /dev/ttyUSB1
e220 ping /dev/ttyUSB0 --from 4 --to 1
e220 send /dev/ttyUSB0 --from 4 --to 1 --text こんにちは
e220 send /dev/ttyUSB0 --to 65535 --hex "01 02 03"
e220 status /dev/ttyUSB0
e220 beacon send /dev/ttyUSB0 --value 9
e220 beacon listen /dev/ttyUSB0 /dev/ttyUSB1 --logs ../logs

# 記録を1画面で見る (ドングルは使わない)
e220 watch session.local --logs ../logs

# lora0 の上で
e220 home --address 1 --logs ../logs
e220 loraping 1
e220 loraping --beacon 9
e220 coap get tab5-lora.local/status
e220 coap post tab5-lora.local/msg "こんにちは"
```

全部の項目は、引数なしの `e220` で出る。

- 同じポートを使えるプログラムは1つ。先に使っているものがあれば、`busy` と出て止まる
- `lora0` が動いているPCでは、ポートを使うコマンド (`listen`、`send`、`ping`、`status` など) は使えない。代わりに `e220 loraping` を使うか、`systemctl --user stop lora0` で止める ([設計](../spec/stack.md))
- 通常モードではモデムの設定を読めない。既定 (115200bps、SF9/125kHz、CH0、Strict Mode) と違うなら、`--baud --sf --bw --channel --packet --strict --carrier` などで伝える

### 設定 (`config`)
- 指定した項目だけを変え、書いた後に読み直して確かめる。`--dry-run`なら書かない
- `--standard` は番号 (アドレス) 以外を標準設定にする。ほかの項目を一緒に書くと、そちらが優先
- ポートは複数書ける。`all` は `/dev/ttyUSB*` の全部
- `--strict on` は、Strict Modeの細かい項目 (`--destination --size --rx-checksum --tx-checksum --aux-wait --low-voltage --carrier`) をまとめて標準にする。1つずつも変えられる。受信の形を変えたら、通常モードのコマンドにも同じものを付ける
- **暗号キー (`--key`) は、モデムから読み出せないので、正しく書けたかを確かめられない。** 書いたら、ドングルどうしで通じるかを試す。キーが違うと通じない。0000が買ったときの値。コマンドの履歴に残ることにも注意
- `--tag` は、ドングルの中に残る名札 (16バイトまで、日本語なら5字)。動作には影響しない
- `scan` は、挿したドングルの設定を順に表示し、`--save` のフォルダに保存する。通常モードのドングルにも問い合わせてしまい、意味のない短い電波が出ることがあるので、先にスイッチを2つともOFFにする

### 文字の預かり役 (`home`)
`lora0` の上で動く。文字を受け、打った文字をCoAPで送り、届かなければ預かる。受けたpingと一緒に[記録](../spec/log-format.md)する。pingと速度測定に答えるのは `net` ([14](../exp/2026-12/14-coap.md))。サービスにもできる ([13](../exp/2026-12/13-ip-over-lora.md#預かり役も常設する))。

### 遠くへ4ビットだけ (`beacon`)
`send` は同じ値を送り続け、`listen` は受信率と、値が確定したかを1画面に出す。ドングルを抜いても、挿し直せば続ける。`send` のサービスは `lora-beacon.service` で、`lora0` の上で動く (`e220 loraping --beacon 9` と同じ)。`lora0` を止めずに聞くのは `e220 loraping --listen`。手順は [exp/15](../exp/2026-12/15-one-way-beacon.md)。

### IPを運ぶ (`net`)
`net` は、IPv4とIPv6 (6LoWPANで圧縮) を電波で運ぶネットワークインターフェースを作る。`--l2` を付けると、IPを通さないpingと速度測定に自分で答え、`e220 loraping` の頼みでpingやビーコンを送る。使い方は [exp/13](../exp/2026-12/13-ip-over-lora.md)、設計は [spec/stack.md](../spec/stack.md)。

ライブラリの `coap` は、文字メッセージをCoAPで送るための部品 (送り直し、重複の判定、預かり)。Tab5のアプリと `e220 home` が使う。[exp/14](../exp/2026-12/14-coap.md)。

## ライブラリ
```rust
use e220::{linux::SerialPort, protocol::{Decoder, Packet}, Config, Event, Modem, Target};

let config = Config::range_test(3); // モデムの実際の設定と合わせる
let port = SerialPort::open("/dev/ttyUSB0", config.baud)?;
let mut modem = Modem::with_framer(port, config, Decoder::new(&config))?;

modem.send(now_ms, Target::Address { address: 1, channel: 0 }, &Packet::ping(3, 1, 1, 0).encode())?;
while let Some(event) = modem.poll(now_ms)? {
    if let Event::Received { at_ms, item } = event { /* ... */ }
}
modem.wait(20);
```

| 型 | 役割 |
|---|---|
| `Config`、`Strict`、`Rate` など | 設定とレジスタの変換。`Rate`は、モデムにあるSFと帯域幅の組み合わせしか作れない |
| `Configurator` | 設定モードでの読み書き |
| `Modem` | 通常モードでの送受信。`new`はどんなデータも受け、`with_framer`は切り出し方を選べる |
| `Transport` | 移植するときに実装する。`read`、`write`、`wait`の3つ |
| `ModeControl` | M0とM1をつないだ基板だけが実装する。USBドングルではできない ([00](../exp/2026-12/00-mode-control.md)) |

ESP-IDFで使うとき:
```toml
e220 = { git = "https://github.com/ikegam/lora-e220.git", rev = "...", default-features = false }
```

## ドライバが守ること
| 決まり | 理由 |
|---|---|
| 環境ノイズや状態は、`ask_status`か`send_checked`を呼んだときだけ問い合わせる。受信の途中、直後、`expect_until`の時刻まで、送信中は断る | 問い合わせると、受信中のデータが失われる ([03](../exp/2026-12/03-interference.md)、[08](../exp/2026-12/08-strict-mode.md)) |
| 前の送信が終わるころまで、次の送信を断る (`Busy`)。上側の帯域では、送信時間の10倍の休止も待つ | モデムに入りきらない分が失われる ([07](../exp/2026-12/07-airtime-steps.md)) |
| Strict Modeで`0x0A`=0 (空き確認の時間切れなし) の設定を断る | 空き確認を省いている可能性が残る ([08](../exp/2026-12/08-strict-mode.md)) |
| チャンネルは125/250/500kHzで37/36/30まで。上側の帯域 (15/14/13以上) では1パケット32バイト (うち3バイトは宛先とチャンネル) | データシートの9.4節 |
| 送信出力の設定0を断る | 13dBmを超えるおそれがある (正誤表) |
| ver2.0の22S以外には書き込まない | 22Lは出力の表が違う |
| 暗号キーを読み書きの対象から外し、`write_key`だけで書く | 読み出せないので、ほかの設定と一緒に確かめられない |

`ask_status`は、まだ1バイトも届いていない「電波を受信している途中のパケット」までは避けられない。引数の`MayLosePacket`は、それを承知したという印。

## 混んでいて送れなかったとき
Strict Modeの既定は、空き確認を約100msで打ち切る設定 (`0x0A`=`60`)。混んでいると、モデムは送らずに捨てる ([08](../exp/2026-12/08-strict-mode.md))。

- **返事が来るパケット** (pingや文字メッセージ): `send`で送る。返事が来なければ、返事が来る見込みがなくなってから`ask_status`で確かめる。`carrier_sense_timeout()`が`true`なら、電波は出ていない
- **返事が来ないパケット**: `send_checked`で送る。電波を出し終わるころに状態を1回読み、`Event::Sent`か`Event::ChannelBusy`を返す。前の印と取り違えないように、最初に1度`ask_status`を呼んでおく
- 読んだ印は、ドライバが消しておく。送り直すかどうかは呼ぶ側が決める

## 送信時間の計算
`Rate::airtime_us`は、低データレート最適化ありの式で計算する。

- データシートの表4 (200バイト、18通り) とは、すべて一致する。プリアンブルの長さは、この表から逆算した
- 実測と細かく比べたのは**SF7/125kHzだけ** ([07](../exp/2026-12/07-airtime-steps.md))。データのほかに3バイト送る、としているのもこの実測から

## まだわからないこと
- `0x0A`=`00`で空き確認が働くか
- 電波を出している最中に状態を問い合わせると、どうなるか
- 送信側のチェックサム (`tx_checksum`)、WOR、`ModeControl`の動作
- 暗号キーと個体番号 (0xE0〜) の読み書き。データシートの説明だけで作った
- チェックサムなしのStrict Modeで、長さのバイトが何を数えるか

## テスト
```
cargo test
cargo clippy --all-targets
```
実機は使わない。

## ライセンス
[MIT](LICENSE)

## 意地悪な試験
`make -C e220 edge` (約1分、ドングルもrootも不要) は、偽のモデムと相手を使って `e220 net` をいじめる。壊れたパケット、送りすぎ、接続しすぎ、返事をしないモデム、送信中の引き抜きなど。中身は [`edge/attacks.py`](edge/attacks.py)。
