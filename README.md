# LoRa実験 (E220-900T22S(JP) USBドングル4台)

冬休みプロジェクト。LoRaの特性を実測で知る。
M5Stack Tab5向けのアプリも作り、家からどこまで通信できるかを楽しむ。

![箱に並べた4台のLoRa USBドングル](exp/2026-12/photos/top.jpg)

- 機材、DIPスイッチ、設定、プログラムの使い方: [NOTES.md](NOTES.md)
- 元の設定のバックアップ: [exp/2026-12/backup/](exp/2026-12/backup/)、基板の写真: [photos/](exp/2026-12/photos/)
- Rustのドライバ (Linux、Tab5、Webページで共通) とコマンド: [e220/](e220/README.md)
- `lora0` の設計 (スタックの考え方) とL2コマンド: [spec/stack.md](spec/stack.md)
- 論文の原稿 (投稿前): [paper/main.pdf](paper/main.pdf)。`make -C paper` で図から作り直せる

## スマホで受信する
[LoRa受信](https://ikegam.github.io/lora-e220/web/) をAndroidのChromeで開き、ドングルをUSBでつなぐ。アプリは要らない。ビーコンの受信率やpingの往復を見ながら歩き、位置つきの記録をCSVで取り出せる ([使い方](web/README.md))。

## 実験
| 期間 | 内容 |
|---|---|
| [2026-12](exp/2026-12/README.md) | 00〜18。送信時間と混信、到達距離、`lora0` (IPv4、IPv6)、CoAP、一方通行のビーコン |

- 往復で届いたのは約375mまで、一方通行の最も遠い1個は約800m
- 両方向の合計で約1kbps。`lora0` の `ping` は、L2のpingに置き換えて約0.4〜0.8秒

## これからやること
- [ ] 混信実験の続き (違うSFで、強さをそろえて比べる)
- [x] M5Stack Tab5のアプリ (相手の一覧、宛先を選べるメッセージ、距離試験、記録、自動回転、キーボードで文字メッセージ、速度測定ボタン) (USB-Aにドングルを直接挿す。[計画](spec/tab5-driver-plan.md)、コードは [`mym5stack`](https://github.com/ikegam/mym5stack))
- [x] 家側の自動応答 `e220 home` と地図作り [`map.rb`](exp/2026-12/map.rb) (位置はスマホのGPSアプリのGPXを時刻で合わせる)
- [ ] 家からどこまで届くか ([Tab5で往復](exp/2026-12/12-neighborhood-walk.md)と[スマホで一方通行](exp/2026-12/16-phone-walk.md)は、1回ずつ完了。次は家側を屋外の高い所に出す)
- [x] IPv6 (6LoWPAN) をPC、Tab5、スマホのページで話す ([設計](spec/stack.md#ipv6-6lowpan))
- [ ] 6km先への一方通行 ([exp/15](exp/2026-12/15-one-way-beacon.md)、12/28)
- [ ] 汎用のIF: tncattachのコードをそのまま使い、シリアルの無線をsudoなしで `lora0` にする ([exp/16](exp/2026-12/16-pipeattach.md)、コードは [`pipeattach`](https://github.com/ikegam/pipeattach))
- [ ] 屋外での中継、省電力受信 (WOR)

## ライセンス
© 2026 Hiroyuki Ikegami

- プログラム (`*.rb` すべて、Rustの `e220/`): [MIT](LICENSE)。`mym5stack/` と `pipeattach/` は別リポジトリのライセンスに従う
- 実験記録、データ、写真 (`e220/`以外の`*.md`、`exp/` のプログラム以外): [CC BY 4.0](LICENSE-CC-BY-4.0)
- 論文の原稿と図 (`paper/` のうち、プログラムと `data/` を除く): 学会への投稿を予定しているため、自由な利用は許可していない
