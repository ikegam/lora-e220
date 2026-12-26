# lora0 (LoRaの上のIPネットワーク) を、このPCに常設する。管理者で実行する。
# 使い方: sudo ruby setup/install_lora0.rb PORT 番号     (例: /dev/ttyUSB0 1 → 10.220.0.1)
#         sudo ruby setup/install_lora0.rb --remove      元に戻す
#         ruby setup/install_lora0.rb PORT 番号 --show   入れる内容を表示するだけ
# 先に e220/ で cargo build --release をしておく。番号はドングルのアドレス (1〜254)。
# ドングルは「挿す場所」で覚えるので、別の場所に挿し替えたら、もう一度実行する。
require 'fileutils'

UNIT = '/etc/systemd/system/lora0.service'
PROGRAM = '/usr/local/bin/e220'
BUILT = File.join(__dir__, '../e220/target/release/e220')
MTU = 570 # e220/src/main.rs の PIECES と、SF9の197バイトから

def run(*command) = system(*command) || abort("失敗: #{command.join(' ')}")

show = ARGV.delete('--show')
abort '管理者で実行してください (sudo)' unless show || Process.uid.zero?

if ARGV == ['--remove']
  abort 'lora0は入っていません' unless File.exist?(UNIT)
  run('systemctl', 'disable', '--now', 'lora0.service')
  FileUtils.rm_f([UNIT, PROGRAM])
  run('systemctl', 'daemon-reload')
  system('ip', 'link', 'delete', 'lora0', err: File::NULL)
  puts '元に戻しました'
  exit
end

port, number = ARGV
number = Integer(number || '', 10, exception: false)
abort File.readlines(__FILE__).grep(/\A# /)[1, 3].join unless port && number&.between?(1, 254)
abort "#{port} がありません" unless File.exist?(port)
abort 'e220/ で cargo build --release をしてください' unless File.exist?(BUILT)
place = Dir['/dev/serial/by-path/*'].find { |f| File.realpath(f) == File.realpath(port) }
abort "#{port} の挿す場所がわかりません" unless place

unit = <<~UNIT
  [Unit]
  Description=IP over LoRa (lora0, 10.220.0.#{number})
  StartLimitIntervalSec=0

  [Service]
  ExecStartPre=-+/usr/bin/ip tuntap add lora0 mode tun
  ExecStartPre=+/usr/bin/ip addr replace 10.220.0.#{number}/24 dev lora0
  ExecStartPre=+/usr/bin/ip link set lora0 mtu #{MTU} txqueuelen 5 up
  ExecStart=#{PROGRAM} net #{place} --address #{number}
  Restart=always
  RestartSec=5
  DynamicUser=yes
  SupplementaryGroups=uucp
  AmbientCapabilities=CAP_NET_ADMIN
  CapabilityBoundingSet=CAP_NET_ADMIN
  ProtectSystem=strict
  ProtectHome=yes

  [Install]
  WantedBy=multi-user.target
UNIT
if show
  puts unit
  exit
end

FileUtils.install(BUILT, "#{PROGRAM}.new", mode: 0o755, owner: 'root', group: 'root')
File.rename("#{PROGRAM}.new", PROGRAM)
File.write(UNIT, unit)
run('systemctl', 'daemon-reload')
run('systemctl', 'enable', 'lora0.service')
run('systemctl', 'restart', 'lora0.service')
sleep 2
run('ip', '-br', 'addr', 'show', 'lora0')
system('systemctl', '--no-pager', '--lines=5', 'status', 'lora0.service')
