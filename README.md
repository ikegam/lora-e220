# LoRa実験 (E220-900T22S(JP) USBドングル4台)

冬休みプロジェクト。LoRaの特性を実測で知る。
M5Stack Tab5向けのアプリも作り、家からどこまで通信できるかを楽しむ。

![箱に並べた4台のLoRa USBドングル](photos/top.jpg)

- 機材、DIPスイッチ、設定、プログラムの使い方: [NOTES.md](NOTES.md)
- 元の設定のバックアップ: `backup/`、基板の写真: `photos/`
- Rustのドライバ (LinuxとTab5で共通) とコマンド: [e220/](e220/README.md)

## スマホで受信する
[LoRa受信](https://ikegam.github.io/lora-e220/web/) をAndroidのChromeで開き、ドングルをUSBでつなぐ。アプリは要らない。いまは聞くだけで、電波は出さない ([ソース](web/))。

## 実験の目次
| 番号 | 実験 | 状態 | ひとことで |
|---|---|---|---|
| 00 | [DIPをソフトで代用できるか](exp/00-mode-control.md) | 完了 | 改造なしではできない |
| 01 | [データの長さと送信時間](exp/01-speed.md) | 完了 | 197バイトで1.46秒 (SF9/125kHz) 〜 0.13秒 (SF5/500kHz) |
| 02 | [チャンネルをずらすと届くか](exp/02-channel-offset.md) | 完了 | 1つ隣にずらすと0/8 |
| 03 | [同じチャンネルで、違うSFは共存できるか](exp/03-interference.md) | ひとまず完了 | 20dB弱いSF違いなら10/10、31dB強いと0/14、同じSF・同じ強さで7/12 |
| 04 | [3台が1台へ送るとき、どう送れば届くか](exp/04-many-to-one.md) | 完了 | 同時だと1/3、順番に送れば全部届く |
| 05 | [中継すると、どれくらい時間がかかるか](exp/05-relay.md) | 完了 | 3区間で0.5秒。区間の数に比例 |
| 06 | [家の中を歩いて、どこまで届くか](exp/06-indoor-walk.md) | 予行演習 | 一番弱くて-65dBm、抜けなし。家の中では限界が見えない |
| 07 | [送信時間を1バイトずつ測ると、階段になる](exp/07-airtime-steps.md) | SF7とSF9は完了 | 階段の幅は計算どおり。公称より遅い理由がわかった |
| 08 | [Strict Mode (フレームモード) を使う](exp/08-strict-mode.md) | ほぼ完了 | 長さとチェックサム付きで受信できる。混雑時の待ち方を選べる |
| 09 | [Tab5と家の間で、何bps出るか](exp/09-throughput.md) | SF9は完了 | 両方向の合計で約1kbps。交代で送るので、片方向あたり約520bps |
| 10 | [WOR: 寝ている相手を電波で起こす](exp/10-wor.md) | 準備だけ完了 | 測定はこれから |
| 11 | [違うSFが、同じ強さで重なったら届くか](exp/11-sf-overlap.md) | 準備だけ完了 | 測定はこれから |
| 12 | [家からどこまで届くか](exp/12-neighborhood-walk.md) | 1回目は完了 | 往復は約375m、行きだけなら約390mまで (たまに届く程度)。距離より道と建物しだいで、窓際が有利 |
| 13 | [LoRaをネットワークインターフェースにする](exp/13-ip-over-lora.md) | PC2台とTab5で動作 | `lora0` で ping、UDP、TCPが通った。pingの往復は1.7秒。`home.rb` とも同時に使える |

## これからやること
- [ ] 混信実験の続き (違うSFで、強さをそろえて比べる)
- [x] M5Stack Tab5のアプリ (通信、記録、自動回転、キーボードで文字メッセージ、速度測定ボタン) (USB-Aにドングルを直接挿す。[計画](docs/tab5-driver-plan.md)、コードは [`mym5stack` の `lora-range` ブランチ](https://github.com/ikegam/mym5stack/tree/lora-range))
- [x] 家側の自動応答 `home.rb` と地図作り `map.rb` (位置はスマホのGPSアプリのGPXを時刻で合わせる)
- [ ] 家からどこまで届くか ([1回目](exp/12-neighborhood-walk.md)は完了。次は家側を屋外の高い所に出す)
- [ ] 屋外での中継、省電力受信 (WOR)

## ライセンス
© 2026 Hiroyuki Ikegami

- プログラム (`*.rb` すべて、Rustのドライバ `e220/`): [MIT](LICENSE)。`mym5stack/` は別リポジトリのライセンスに従う
- 実験記録、データ、写真 (`e220/`以外の`*.md`、`exp/`、`backup/`、`photos/`): [CC BY 4.0](LICENSE-CC-BY-4.0)
