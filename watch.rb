# 距離試験の状況を1画面にまとめて表示する。記録ファイルを読むだけで、ドングルには触らない。
# 使い方: ruby watch.rb [ほかのPC...]   (例: ruby watch.rb session.local。sshで入れて、~/work/lora-e220 があること)
# Ctrl-Cで終了。
require 'io/console'
require 'open3'

SPAN = 40 # 届いた割合を数えるpingの数
OUTBOX = File.join(__dir__, 'logs/outbox.tsv')
MARKS = '▁▂▃▄▅▆▇█'.chars
C = { green: 32, yellow: 33, red: 31, cyan: 36, dim: 90, bold: 1 }.freeze
Ping = Struct.new(:ms, :seq, :rssi)

def color(text, *names) = "\e[#{names.map { |n| C.fetch(n) }.join(';')}m#{text}\e[0m"
def width(text) = text.gsub(/\e\[[\d;]*m/, '').each_char.sum { |c| c.ord.between?(0x2E80, 0xFFEF) ? 2 : 1 }
def pad(text, size) = text + ' ' * [size - width(text), 0].max
def level(rssi) = rssi.nil? ? :dim : rssi > -90 ? :green : rssi > -115 ? :yellow : :red

receivers = {}
messages = []
notes = []
errors = {}
lock = Mutex.new

add_ping = lambda do |name, ms, seq, rssi|
  list = (receivers[name] ||= [])
  # 番号が大きく戻ったら、Tab5が再起動している
  list.clear if list.any? && seq < list.last.seq - 5
  list << Ping.new(ms, seq, rssi)
  list.shift if list.size > 400
end

on_home = lambda do |name, line|
  ms, event, _, seq, rssi, = line.split(',')
  ms = ms.to_i
  case event
  when 'ping' then add_ping[name, ms, seq.to_i, rssi&.then { |r| r.empty? ? nil : r.to_i }]
  when 'busy' then notes << [ms, '混雑のため送信をやめた', :yellow]
  when 'bench' then notes << [ms, "速度測定に答えた (#{seq}個受信)", :cyan]
  when 'disconnect' then notes << [ms, '返事役のドングルが外れた', :red]
  when 'connect' then notes << [ms, '返事役のドングルにつながった', :dim]
  end
  notes.shift while notes.size > 50
end

on_listen = lambda do |name, line|
  ms, port, kind, _, _, seq, rssi = line.split(',')
  add_ping["#{name} #{File.basename(port)}", ms.to_i, seq.to_i, rssi.to_s.empty? ? nil : rssi.to_i] if kind == 'ping'
end

on_message = lambda do |_, line|
  ms, direction, peer, rssi, text = line.split("\t", 5)
  messages << [ms.to_i, direction, peer, rssi, text]
  messages.shift if messages.size > 50
end

follow = lambda do |name, command, handler|
  Thread.new do
    loop do
      Open3.popen2(*command, err: File::NULL) do |input, output, _|
        input.close
        output.set_encoding(Encoding::UTF_8)
        output.each_line do |line|
          line = line.scrub('?')
          next unless line.match?(/\A\d+[,\t]/)
          lock.synchronize { errors.delete(name); handler.call(name, line.chomp) }
        end
      end
      lock.synchronize { errors[name] = 'つながりません。つなぎ直しています' }
      sleep 3
    end
  end
end

here = Socket.gethostname rescue `hostname`.strip
logs = File.join(__dir__, 'logs')
day = Time.now.strftime('%Y%m%d')
follow["#{here} 返事役", ['tail', '-n', '600', '-F', "#{logs}/home-#{day}.csv"], on_home]
follow['メッセージ', ['tail', '-n', '50', '-F', "#{logs}/messages-#{day}.tsv"], on_message]
follow[here, ['tail', '-n', '1200', '-F', "#{logs}/listen-#{day}.csv"], on_listen]
ARGV.each do |host|
  follow[host.delete_suffix('.local'),
         ['ssh', '-o', 'BatchMode=yes', '-o', 'ConnectTimeout=8', '-o', 'ServerAliveInterval=10', host,
          "tail -n 400 -F work/lora-e220/logs/listen-#{day}.csv"], on_listen]
end

def draw(receivers, messages, notes, errors)
  now = (Time.now.to_f * 1000).to_i
  # 外したドングルは5分で表から消す。どれも古いときは消さない
  newest = receivers.values.filter_map { |l| l.last&.ms }.max
  shown = receivers.reject { |_, l| l.empty? || newest - l.last.ms > 300_000 }
  out = [color("LoRa 受信状況   #{Time.now.strftime('%H:%M:%S')}", :bold), '']
  if newest.nil?
    out << 'まだTab5の電波を受けていません'
  else
    age = [(now - newest) / 1000, 0].max
    top = shown.values.map { |l| l.last.seq }.max
    out << if age <= 8 then color("● 受信中   ping ##{top}   #{age}秒前", :green, :bold)
           elsif age <= 30 then color("▲ 途切れています   最後は#{age}秒前 ##{top}", :yellow, :bold)
           else color("✕ 届いていません   最後は#{age / 60}分#{age % 60}秒前 ##{top}", :red, :bold)
           end
    out << ''
    out << color(pad('受信機', 20) + pad('強さ', 10) + pad("直近#{SPAN}回", 14) + '強さの変化 (新しいほど右、×は抜け)', :dim)
    first = [shown.values.map { |l| l.first.seq }.min, top - SPAN + 1].max
    shown.sort.each do |name, list|
      got = list.to_h { |p| [p.seq, p] }
      range = (first..top).to_a
      hits = range.count { |s| got.key?(s) }
      last = list.last
      graph = range.map do |s|
        p = got[s] or next color('×', :red)
        mark = p.rssi ? MARKS[((p.rssi + 130) * 8 / 110).clamp(0, 7)] : MARKS.last
        color(mark, level(p.rssi))
      end.join
      strength = last.seq == top ? color(last.rssi ? "#{last.rssi}dBm" : '強すぎ', level(last.rssi)) : color('抜け', :red)
      out << pad(name, 20) + pad(strength, 10) + pad("#{hits}/#{range.size}", 14) + graph
    end
  end
  errors.each { |name, text| out << color("#{name}: #{text}", :yellow) }
  waiting = File.foreach(OUTBOX).count rescue 0
  out << '' << color('メッセージ (新しい順)', :dim) + (waiting.positive? ? color("   家で預かり中 #{waiting}通", :yellow) : '')
  out << color('まだありません', :dim) if messages.empty?
  messages.last(8).reverse_each do |ms, direction, peer, rssi, text|
    time = Time.at(ms / 1000).strftime('%H:%M:%S')
    out << case direction
           when 'in' then "#{time}  #{color("#{peer}番 → 家", :cyan)}  #{color(text, :bold)}  #{color(rssi.to_s.empty? ? '' : "#{rssi}dBm", :dim)}"
           when 'out' then "#{time}  #{color("家 → #{peer}番", :green)}  #{text}  #{color('届いた', :dim)}"
           else "#{time}  #{color("家 → #{peer}番", :red)}  #{text}  #{color('届かなかった', :red)}"
           end
  end
  out << '' << color('できごと', :dim)
  notes.last(4).reverse_each { |ms, text, tone| out << "#{Time.at(ms / 1000).strftime('%H:%M:%S')}  #{color(text, tone)}" }
  rows = IO.console&.winsize&.first || 24
  print "\e[H", out.first(rows - 1).map { |l| "#{l}\e[K\n" }.join, "\e[J"
end

begin
  print "\e[?1049h\e[?25l"
  loop do
    lock.synchronize { draw(receivers, messages, notes, errors) }
    sleep 0.5
  end
rescue Interrupt
  nil
ensure
  print "\e[?25h\e[?1049l"
end
