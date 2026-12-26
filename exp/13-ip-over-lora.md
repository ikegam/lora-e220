# 13 LoRaをネットワークインターフェースにする (lora0)

- 趣旨: ドングルを `/dev/ttyUSB0` という文字の出入り口ではなく、`lora0` というIPネットワークの口として使う
- 日付: 2026-12-26 / 状態: 2台のPCとTab5の間で動作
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

### Tab5 (10.220.0.3)
Tab5のアプリは `ping` に答え、UDPの5000番に来た文字を画面に出して「Tab5に届きました」と返す。文字はUTF-8で120バイトまで。

`home.rb` を `lora0` と同時に動かし、Tab5が5秒おきに自分のpingも出している中で測った。

| 試したこと | 結果 |
|---|---|
| 1番 → Tab5 の `ping` (3秒おき) | 4/5、往復1.73秒 |
| 2番 → Tab5 の `ping` (3秒おき) | 5/5、往復1.73秒 |
| UDPで文字を送り、返事をもらう | 1/2、1.8秒。UDPは送り直さない |
| Tab5自身のping (`home.rb` が答える) | 20回中17回OK、往復0.77秒。残りは混雑2回、失敗1回 |
| `home.rb` からTab5への文字 | 1/1、約1秒 |
| 1番 → 2番 の `ping` (3秒おき) | 4/5、往復1.70〜2.2秒 |

全員が1つのチャンネルを使い、送っている間は受けられない。失敗は、Tab5のpingと重なったためとみられる。Tab5は、IPの返事のすぐあとに自分のpingを出して、重なりを減らしている。

文字は、どちらのPCからでも送れる。
```sh
nc -u 10.220.0.3 5000
```

## 見つけたモデムの癖
前のパケットが終わる瞬間に次を書き込むと、モデムは**届きかけの分だけを送り、残りを捨てる**。大きなpingは最初、これで全部失敗した。

197バイトの直後に60バイトを送り、書き込む時刻をずらして測った (`measure/back_to_back.rb`、各3回)。0msは計算上の終わり。

| ずらし | -600 | -60 | -30 | -15 | **0** | +15 | +30 | +60 |
|---|---|---|---|---|---|---|---|---|
| 届いた | 3 | 3 | 2 | 3 | **1** | 3 | 2 | 2 |

0msの失敗2回は、どちらも43バイトで切れていた。ほかの失敗3回は丸ごと消えていて、Tab5のpingとの衝突が疑わしい。ドライバは30ms余分に待つようにした。

## 見つけたUSBの癖
Tab5では最初、普通の `ping` だけがほとんど失敗した。大きさを変えると、原因が分かれた。

| `ping -s` | 50 | **56 (標準)** | 62 |
|---|---|---|---|
| ドングルからUSBに出る長さ | 90 | **96** | 102 |
| 届いた | 6/6 | **1/6** | 6/6 |

CH340のUSBパケットは32バイト。長さがちょうど32の倍数だと、終わりを示す短いパケットが来ないので、Tab5側の受信がいつまでも終わらない。1回の受信を32バイトにして直した (直したあとは6/6)。Linuxでは起きない。

## 作りの要点
- **TUNを選んだ。** TAPは毎回14バイト増え、ARPの往復も要るので、約1kbpsでは無駄が大きい
- 1つの電波に190バイトまで。IPパケットは最大570バイト (3つに分割)。1つでも欠けたら全部捨てる。送り直しはTCPや使うプログラムに任せる
- **CRCを付けた。** 限界の近くでは、化けたパケットが届くため ([12](12-neighborhood-walk.md))
- 送ったあとは、相手が短い返事をする時間を空ける。LinuxのTCPは1秒で送り直すので、送ったばかりと同じものは電波に出さない。この2つがないと、送り直しが相手の返事とぶつかって、TCPはつながらなかった
- **受けるのは、pingと許可したポート (標準は5000番と、CoAPの5683番) だけ。** LoRaには暗号も送信者の確認もなく、近くの誰でも送れるため。ブロードキャストやマルチキャストも電波に出さない

## 常設のしかた
sudoは要らない。インターフェースはNetworkManagerが作り、中身はユーザーのサービスが運ぶ。ログイン中、ドングルを挿すとサービスとインターフェースが動きだし、抜くと両方とも止まる。`nmcli` は、そのPCの画面の前の端末で実行する。ssh越しだと断られる。

`N` はドングルのアドレス。`PORT` は `ls /dev/serial/by-id/` で調べる。この名前なら、どのUSBの口に挿しても動く。ただし、ドングルに固有の番号がないので、同じCH340の機器を2つ挿すと区別できない。そのときは `/dev/serial/by-path/` の名前で口を決める。

```sh
cd e220
N=1
PORT=/dev/serial/by-id/usb-1a86_USB_Serial-if00-port0

cargo build --release
install -Dm755 target/release/e220 ~/.local/bin/e220
install -Dm644 lora0.service ~/.config/systemd/user/lora0.service
printf 'PORT=%s\nADDRESS=%s\n' "$PORT" "$N" > ~/.config/lora0.conf

# このドングルの抜き挿しに合わせて動かす
DEVICE=$(systemd-escape -p --suffix=device "$PORT")
mkdir -p ~/.config/systemd/user/lora0.service.d
printf '[Unit]\nBindsTo=%s\nAfter=%s\n\n[Install]\nWantedBy=%s\n' "$DEVICE" "$DEVICE" "$DEVICE" \
  > ~/.config/systemd/user/lora0.service.d/port.conf

nmcli connection add type tun con-name lora0 ifname lora0 mode tun owner "$(id -u)" autoconnect no \
  ipv4.method manual ipv4.addresses "10.220.0.$N/24" ipv4.never-default yes \
  ipv4.routes "10.220.0.0/24 mtu=570" ipv4.route-metric 50 \
  link.tx-queue-length 5 ipv6.method disabled

systemctl --user daemon-reload
systemctl --user enable --now lora0   # ドングルを挿した状態で
```
`PORT` を変えるときは、`systemctl --user disable --now lora0` のあと、`lora0.conf` と `port.conf` を作り直して、もう一度 `enable --now` する。

以前の版 (ログイン中ずっと動く) から替えるときは、先に `systemctl --user disable --now lora0 lora-names lora-home` で止め (入れていないものは省く)、サービスのファイルを入れ直して `port.conf` を作る。接続は `nmcli connection modify lora0 connection.autoconnect no` で直す。

### 名前
mDNSはLoRaに流さない (全員に聞いて全員が答えるので、1kbpsでは重い)。代わりに、`avahi-publish` で各PCに名前を登録する。電波は使わない。`ping -i 3 tab5-lora.local` のように使える。`lora0` と一緒に動き、一緒に止まる。台数や名前が違うときは `lora-names.service` を直す。
```sh
install -Dm644 lora-names.service ~/.config/systemd/user/lora-names.service
systemctl --user daemon-reload
systemctl --user enable --now lora-names
```

元に戻す:
```sh
systemctl --user disable --now lora0
nmcli connection delete lora0
rm -r ~/.local/bin/e220 ~/.config/systemd/user/lora0.service{,.d} ~/.config/lora0.conf
```

新しい版に替えるときは、`cargo build` と2つの `install` のあと、`systemctl --user daemon-reload` と `systemctl --user restart lora0`。

## e220 home と同時に使う
`lora0` が動いている間、ドングルは `e220 net` が握っている。IP以外のパケットは `$XDG_RUNTIME_DIR/lora0-raw` に流れるので、`e220 home` や `e220 listen` には、`/dev/ttyUSB…` の代わりにこれを渡す。
```sh
e220 home $XDG_RUNTIME_DIR/lora0-raw --address 1
```
- 一度に使えるプログラムは1つ
- `e220 home` の返事はIPより先に送る。Tab5は2秒しか待たないため
- 文字はCoAPで送り、届かなければ預かる ([14](14-coap.md))
- 混雑の問い合わせには、IPを10秒以上使っていないときだけ答える。問い合わせると、受信中のパケットを失うことがあるため
- 上の実験をしたときの `home.rb` は、`e220 home` の元になったRuby版
- `measure/` のスクリプトは、`systemctl --user stop lora0` で止めてからドングルで直接使う

### 返事役も常設する
`e220 home` をサービスにすると、`lora0` が動いている間はいつでも返事をし、文字を預かる。`lora0.conf` の `ADDRESS` を使う。記録の場所は `~/work/lora-e220/logs` なので、違うなら `lora-home.service` を直す。
```sh
install -Dm755 target/release/e220 ~/.local/bin/e220
install -Dm644 lora-home.service ~/.config/systemd/user/lora-home.service
systemctl --user daemon-reload
systemctl --user enable --now lora-home
```
`lora0-raw` を使えるのは1つだけなので、端末で `e220 home` を動かすときは `systemctl --user stop lora-home` で止める。サービスのまま文字を送り、受けたものを見るには:
```sh
echo こんにちは > $XDG_RUNTIME_DIR/lora-home/say
journalctl --user -fu lora-home
```
元に戻す:
```sh
systemctl --user disable --now lora-home
rm ~/.config/systemd/user/lora-home.service
```
