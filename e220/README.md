# e220

LoRaモデム E220-900T22S(JP) (ファームウェア ver2.0) のRustドライバ。同じソースがLinuxと、ESP-IDFのstd環境 (M5Stack Tab5など) で動く。

- `no_std` + `alloc`。通信、待ち時間、時計は呼ぶ側が渡す
- 設定の読み書き、送受信、Strict Mode、送信時間の計算
- [距離試験とメッセージの電文](../docs/protocol.md) (`e220::protocol`)
- Linuxのシリアルポートとコマンド `e220` (フィーチャー `linux`、既定で有効。依存は`libc`だけ)

**実機ではまだ動かしていない。** 確認したのは、擬似端末につないだ偽のモデムとのやり取りまで。

## コマンド
```
cargo install --path e220

# 設定モード (DIP OFF・OFF)
e220 info /dev/ttyUSB0
e220 config /dev/ttyUSB0 --address 4 --sf 9 --bw 125 --strict on --dry-run

# 通常モード (DIP ON・ON)
e220 listen /dev/ttyUSB0
e220 ping /dev/ttyUSB0 --from 4 --to 1
e220 send /dev/ttyUSB0 --from 4 --to 1 --text こんにちは
e220 send /dev/ttyUSB0 --to 65535 --hex "01 02 03"
e220 status /dev/ttyUSB0
```

- `config`は、指定した項目だけを変え、書いた後に読み直して確かめる。`--dry-run`なら書かない。暗号キーには触れない
- 通常モードではモデムの設定を読めない。既定 (115200bps、SF9/125kHz、CH0、Strict Mode) と違うなら `--baud --sf --bw --channel --packet --strict --carrier` で伝える
- 同じポートを`home.rb`などが使っているときは、先に止める。両方が開くと、受信データを取り合う

`net` は、IPv4を電波で運ぶネットワークインターフェースを作る。`--raw` を付けると、IP以外のパケットをほかのプログラムがシリアルポートのように使える。使い方は [exp/13](../exp/13-ip-over-lora.md)。

`coap` は、文字メッセージをCoAPで送るための部品 (送り直し、重複の判定、預かり)。Tab5のアプリが使う。[exp/14](../exp/14-coap.md)。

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
| `ModeControl` | M0とM1をつないだ基板だけが実装する。USBドングルではできない ([00](../exp/00-mode-control.md)) |

ESP-IDFで使うとき:
```toml
e220 = { git = "https://github.com/ikegam/lora-e220.git", rev = "...", default-features = false }
```

## ドライバが守ること
| 決まり | 理由 |
|---|---|
| 環境ノイズや状態は、`ask_status`か`send_checked`を呼んだときだけ問い合わせる。受信の途中、直後、`expect_until`の時刻まで、送信中は断る | 問い合わせると、受信中のデータが失われる ([03](../exp/03-interference.md)、[08](../exp/08-strict-mode.md)) |
| 前の送信が終わるころまで、次の送信を断る (`Busy`)。上側の帯域では、送信時間の10倍の休止も待つ | モデムに入りきらない分が失われる ([07](../exp/07-airtime-steps.md)) |
| Strict Modeで`0x0A`=0 (空き確認の時間切れなし) の設定を断る | 空き確認を省いている可能性が残る ([08](../exp/08-strict-mode.md)) |
| チャンネルは125/250/500kHzで37/36/30まで。上側の帯域 (15/14/13以上) では1パケット32バイト (うち3バイトは宛先とチャンネル) | データシートの9.4節 |
| 送信出力の設定0を断る | 13dBmを超えるおそれがある (正誤表) |
| ver2.0の22S以外には書き込まない | 22Lは出力の表が違う |

`ask_status`は、まだ1バイトも届いていない「電波を受信している途中のパケット」までは避けられない。引数の`MayLosePacket`は、それを承知したという印。

## 混んでいて送れなかったとき
Strict Modeの既定は、空き確認を約100msで打ち切る設定 (`0x0A`=`60`)。混んでいると、モデムは送らずに捨てる ([08](../exp/08-strict-mode.md))。

- **返事が来るパケット** (pingや文字メッセージ): `send`で送る。返事が来なければ、返事が来る見込みがなくなってから`ask_status`で確かめる。`carrier_sense_timeout()`が`true`なら、電波は出ていない
- **返事が来ないパケット**: `send_checked`で送る。電波を出し終わるころに状態を1回読み、`Event::Sent`か`Event::ChannelBusy`を返す。前の印と取り違えないように、最初に1度`ask_status`を呼んでおく
- 読んだ印は、ドライバが消しておく。送り直すかどうかは呼ぶ側が決める

## 送信時間の計算
`Rate::airtime_us`は、低データレート最適化ありの式で計算する。

- データシートの表4 (200バイト、18通り) とは、すべて一致する。プリアンブルの長さは、この表から逆算した
- 実測と細かく比べたのは**SF7/125kHzだけ** ([07](../exp/07-airtime-steps.md))。データのほかに3バイト送る、としているのもこの実測から

## まだわからないこと
- `0x0A`=`00`で空き確認が働くか
- 電波を出している最中に状態を問い合わせると、どうなるか
- 送信側のチェックサム (`tx_checksum`)、WOR、`ModeControl`の動作
- チェックサムなしのStrict Modeで、長さのバイトが何を数えるか

## テスト
```
cargo test
cargo clippy --all-targets
```
実機は使わない。

## ライセンス
[MIT](LICENSE)
