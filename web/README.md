# スマホのChromeでドングルを使う

[ページを開く](https://ikegam.github.io/lora-e220/web/)。ChromeでドングルをUSBにつないで使う。電波を出すのは、ビーコン、loraping、文字を送るときと、自分の番号あてのpingや文字に返事をするときだけ。Androidでは直接USBを、PCではシリアルポート (Web Serial) を使う。PCで`lora0`などが使っているドングルは選ばないこと。

- `rust/`: [`e220`](../e220/) ドライバをWebAssemblyにする部分。モデムとCH340、IPv6 (6LoWPAN) とCoAPの扱いは、すべてここ
- `lora.js`: WebUSB、Web Serialとの受け渡し
- `track.js`: ビーコンの受信率、保存する記録、CSV
- `index.html`: 画面

## 歩いて、どこまで聞こえるかを調べる
1. 家のPCで `systemctl --user start lora-beacon` ([exp/15](../exp/2026-12/15-one-way-beacon.md))。約2秒おきに電波を出し続ける。`lora0` もそのまま使える
2. スマホでドングルをつなぎ、位置情報を許可する。**使う間は画面を開いたままにする** (画面は自動では消えない)
3. 直近1分の受信率、最後に聞こえてからの時間、強さが出る。受かるたびに、位置と一緒に1行記録する。聞こえない場所も分かるように、位置だけの行も10秒おきかそれより長い間隔で残す
4. 終わったら「CSVで保存」。家のPCは `systemctl --user stop lora-beacon`

### ビーコンを送る
「2秒おきに送る」を入れると、スマホが全員あてに送り続ける。値は「自分の番号」(1〜15)。送った番号と位置を `beacon-sent` として記録するので、受けた側の記録と番号で突き合わせれば、どこから届いたかが分かる。受けるのは `e220 loraping --listen` を動かしたPC。その間、PCはpingにも答えない。

### loraping
往復できるかを、IPを通さずに確かめる (arpingのように)。自分のドングルと相手の番号 (ラベルの番号) を入れて「ping」を押すと、往復の時間と、両側での強さが出る。返事をするのは、`lora0` が上がっているPC、新しいアプリのTab5、番号を入れてこのページを開いているスマホ。自分の番号が違うと、返事は届かない。

### 文字を送る (IPv6)
「自分の番号」を入れると、スマホもIPv6の局になる ([6LoWPAN](../docs/stack.md#ipv6-6lowpan))。アドレスは `fd0a:dc00:e220::ff:fe00:番号` (16進)。「相手」の `lora-home` に、CoAPで文字を送れる。相手も新しい版で、ufwが5683番を通していることが要る。返事がなければ2回まで送り直し、結果を画面と記録に残す。

PCからスマホへは `ping fd0a:dc00:e220::ff:fe00:3` や `e220 coap post '[fd0a:dc00:e220::ff:fe00:3]/msg' こんにちは`。届くのは、ページでドングルをつないでいる間だけ。

記録はそのブラウザの中だけに保存し、ページを閉じても残る。どこにも送らない。**CSVには自宅などの位置が入るので、公開しない。**

## 公開
`main` にpushすると、GitHub Actions ([設定](../.github/workflows/pages.yml)) がテストし、`e220.wasm` を作り、全部のMarkdownをページにして公開する。手で作るものはない。

手元で試すとき:
```sh
rustup target add wasm32-unknown-unknown
cd web/rust
cargo test
cargo build --release --target wasm32-unknown-unknown
install -m644 target/wasm32-unknown-unknown/release/e220_web.wasm ../e220.wasm
node --test ..
```
