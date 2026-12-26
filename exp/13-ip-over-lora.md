# 13 LoRaをネットワークインターフェースにする (lora0)

- 趣旨: ドングルを `/dev/ttyUSB0` という文字の出入り口ではなく、`lora0` というIPネットワークの口として使う
- 日付: 2026-12-26 / 状態: 2台のPCの間で動作。Tab5は未対応
- 条件: 1番 (lager) と2番 (session)、家の中 (約-45dBm)、SF9/125kHz、CH0、Strict Mode。Tab5の3番が5秒おきにpingを出している中で測定
- 作り: 常駐プログラム `e220 net` (Rust、[e220/](../e220/README.md)) がTUNとドングルの間を運ぶ。IPは `10.220.0.番号`

## 結果
| 試したこと | 結果 |
|---|---|
| `ping` (84バイト) | 6/6、往復1.70秒 |
| `ping -s 400` (428バイト、3つに分割) | 2/2、往復7.4〜7.6秒 |
| UDP (15バイトの文字を送り、返してもらう) | 3/3、1.2〜1.3秒 |
| TCP (接続、1行送る、1行受ける) | 2/2、6.3〜6.4秒 |

回数は少ない。遠い所や、混んでいるときは試していない。

## 見つけたモデムの癖
前のパケットが終わる瞬間に次を書き込むと、モデムは**届きかけの分だけを送り、残りを捨てる**。大きなpingは最初、これで全部失敗した。

197バイトの直後に60バイトを送り、書き込む時刻をずらして測った (`measure/back_to_back.rb`、各3回)。0msは計算上の終わり。

| ずらし | -600 | -60 | -30 | -15 | **0** | +15 | +30 | +60 |
|---|---|---|---|---|---|---|---|---|
| 届いた | 3 | 3 | 2 | 3 | **1** | 3 | 2 | 2 |

0msの失敗2回は、どちらも43バイトで切れていた。ほかの失敗3回は丸ごと消えていて、Tab5のpingとの衝突が疑わしい。ドライバは30ms余分に待つようにした。

## 作りの要点
- **TUNを選んだ。** TAPは毎回14バイト増え、ARPの往復も要るので、約1kbpsでは無駄が大きい
- 1つの電波に190バイトまで。IPパケットは最大570バイト (3つに分割)。1つでも欠けたら全部捨てる。送り直しはTCPや使うプログラムに任せる
- **CRCを付けた。** 限界の近くでは、化けたパケットが届くため ([12](12-neighborhood-walk.md))
- 送ったあとは、相手が短い返事をする時間を空ける。LinuxのTCPは1秒で送り直すので、送ったばかりと同じものは電波に出さない。この2つがないと、送り直しが相手の返事とぶつかって、TCPはつながらなかった
- **受けるのは、pingと許可したポート (標準は5000番) だけ。** LoRaには暗号も送信者の確認もなく、近くの誰でも送れるため。ブロードキャストやマルチキャストも電波に出さない

## 常設のしかた
sudoは要らない。インターフェースはNetworkManagerが作り、中身はユーザーのサービスが運ぶ (ログイン中に動く)。`nmcli` は、そのPCの画面の前の端末で実行する。ssh越しだと断られる。

`N` はドングルのアドレス。`PORT` は `ls /dev/serial/by-path/` で調べる。挿す場所を変えたら書き直す。

```sh
cd e220
N=1
PORT=/dev/serial/by-path/...

cargo build --release
install -Dm755 target/release/e220 ~/.local/bin/e220
install -Dm644 lora0.service ~/.config/systemd/user/lora0.service
printf 'PORT=%s\nADDRESS=%s\n' "$PORT" "$N" > ~/.config/lora0.conf

nmcli connection add type tun con-name lora0 ifname lora0 mode tun owner "$(id -u)" \
  ipv4.method manual ipv4.addresses "10.220.0.$N/24" ipv4.never-default yes \
  ipv4.routes "10.220.0.0/24 mtu=570" ipv4.route-metric 50 \
  link.tx-queue-length 5 ipv6.method disabled

systemctl --user daemon-reload
systemctl --user enable --now lora0
```

元に戻す:
```sh
systemctl --user disable --now lora0
nmcli connection delete lora0
rm ~/.local/bin/e220 ~/.config/systemd/user/lora0.service ~/.config/lora0.conf
```

`lora0` が動いている間、そのドングルは `home.rb` や `listen.rb` では使えない。`systemctl --user stop lora0` で止める。
