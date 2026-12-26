# スマホのChromeでドングルを使う

[ページを開く](https://ikegam.github.io/lora-e220/web/)。ChromeでドングルをUSBにつないで使う。今は受信だけ。Androidでは直接USBを、PCではシリアルポート (Web Serial) を使う。PCで`lora0`などが使っているドングルは選ばないこと。

- `rust/`: [`e220`](../e220/) ドライバをWebAssemblyにする部分。モデムとCH340の扱いは、すべてここ
- `lora.js`: WebUSB、Web Serialとの受け渡し
- `index.html`: 画面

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
