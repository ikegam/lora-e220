# スマホのChromeでドングルを使う

[ページを開く](https://ikegam.github.io/lora-e220/web/)。ChromeでドングルをUSBにつないで使う。電波を出すのは、ビーコン、ping、文字を送るときと、自分の番号あてのpingや文字に返事をするときだけ。Androidでは直接USBを、PCではシリアルポート (Web Serial) を使う。PCで`lora0`などが使っているドングルは選ばないこと。

- `rust/`: PCやTab5と同じ[pipeattach](https://github.com/ikegam/pipeattach)のライブラリをWebAssemblyにする部分。ブラウザにはIPの実装がないので、その上に小さなIPv4 (`ip.rs`) を載せている。CH340の設定とCoAPもここ
- `lora.js`: WebUSB、Web Serialとの受け渡し
- `track.js`: 局ごとのビーコンの数、保存する記録、CSV
- `index.html`: 画面

## 歩いて、どこまで聞こえるかを調べる
1. 送る側で、UDPの「値 時刻」を `10.220.0.255` の5009番へ出し続ける。PCは [ip-beacon](../exp/2026-12/19-beacon/ip-beacon.service)、Tab5は `lora0` アプリ。`e220 beacon send` の古い形式は数えない
2. スマホでドングルをつなぎ、位置情報を許可する。**使う間は画面を開いたままにする** (画面は自動では消えない)
3. 値ごとに、受けた個数、最後に聞こえてからの時間、強さが出る。初めて聞こえたときと、1分以上途切れたあとに聞こえたときは、スマホが振動する。受かるたびに、位置と一緒に1行記録する。聞こえない場所も分かるように、位置だけの行も10秒おきかそれより長い間隔で残す
4. 終わったら「CSVで保存」。ビーコンの `seq` は送った時刻 (送る側の時計のUNIX時間)、`peer` は送った局の番号。別のアプリを前に出している間に届いた分は、戻ったときにまとめて記録されるので、`time` と位置は遅れる。場所は `seq` とGPSの記録を突き合わせて求める。ためておけるのは約60個で、超えた分は失われる (Androidで約4分外したとき、66個が残った)

### ビーコンを送る
「約4秒おきに送る」を入れると、スマホが全員あてに送り続ける。値は「自分の番号」(1〜15)。送った時刻と位置を `beacon-sent` として記録するので、受けた側の記録と時刻で突き合わせれば、どこから届いたかが分かる。受ける側は、`pipeattach@lora0` が動いているPC ([heard.rb](../exp/2026-12/19-beacon/heard.rb)) か、Tab5の `lora0` アプリ。

### ping
自分のドングルと相手の番号 (ラベルの番号) を入れて「ping」を押すと、往復の時間と、両側での強さが出る。ふつうのIPのpingで、pipeattachが16バイトに縮めて送る。答えるのは、`lora0` が上がっているPC、Tab5の `lora0` アプリ、番号を入れてこのページを開いているスマホ。自分の番号が違うと、返事は届かない。

### 文字を送る
「自分の番号」を入れると、スマホも `lora0` の局 `10.220.0.番号` になる。「相手」の `lora-home` に、CoAPで文字を送れる。相手のufwが5683番を通していることが要る。返事がなければ送り直し、結果を画面と記録に残す。

PCからスマホへは `ping 10.220.0.3` や `e220 coap post 10.220.0.3/msg こんにちは`。届くのは、ページでドングルをつないでいる間だけ。IPv6には、いまは答えない。

記録はそのブラウザの中だけに保存し、ページを閉じても残る。どこにも送らない。**CSVには自宅などの位置が入るので、公開しない。**

## 公開
`main` にpushすると、GitHub Actions ([設定](../.github/workflows/pages.yml)) がテストし、`e220.wasm` を作り、全部のMarkdownをページにして公開する。手で作るものはない。

手元で試すとき:
```sh
rustup target add wasm32-unknown-unknown   # Cコンパイラはclang (pipeattachがtncattachのKISS.cを使う)
cd web/rust
cargo test
cargo build --release --target wasm32-unknown-unknown
install -m644 target/wasm32-unknown-unknown/release/e220_web.wasm ../e220.wasm
node --test ..
```
