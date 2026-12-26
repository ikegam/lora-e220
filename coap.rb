# LoRaの相手に、CoAPで1回だけ聞く、送る。lora0 が動いているPCで使う。
# 使い方: ruby coap.rb get tab5-lora.local/status
#         ruby coap.rb post tab5-lora.local/msg "こんにちは"
# 返事がなければ、間を空けて3回まで送る。預けておきたい文字は home.rb で打つ。
require 'socket'
require_relative 'lib/coap'

method, target, text = ARGV
host, path = target.to_s.delete_prefix('coap://').split('/', 2)
abort '使い方: ruby coap.rb get HOST/status | post HOST/msg "文字"' unless path && { 'get' => 2, 'post' => 3 }[method] == ARGV.size
text &&= Coap.printable(text) || abort("文字は1〜#{Coap::TEXT_MAX}バイト (日本語なら40字まで) です")

now = -> { Process.clock_gettime(Process::CLOCK_MONOTONIC) }
options = path.split('/').map { |p| [Coap::URI_PATH, p] }
options << [Coap::CONTENT_FORMAT, ''] if text
request = Coap::Message.new(type: :con, code: text ? '0.02' : '0.01', mid: rand(0x10000), options:, payload: text || '')
exchange = CoapExchange.new(request)
address = Addrinfo.getaddrinfo(host, Coap::PORT, :INET, :DGRAM).first
socket = UDPSocket.new
socket.connect(address.ip_address, Coap::PORT)
begin
  until exchange.dead?(now.())
    if exchange.due?(now.())
      socket.send(exchange.bytes, 0)
      started ||= now.()
      exchange.sent(now.())
    end
    next unless socket.wait_readable(0.1)
    answer = exchange.answer(socket.recv(1500)) or next
    body = answer.payload.force_encoding(Encoding::UTF_8).scrub('?').gsub(/[[:cntrl:]]/, ' ')
    puts "#{answer.type == :rst ? '断られました' : answer.code} #{body} (#{(now.() - started).round(2)}秒、#{exchange.tries}回目)"
    exit answer.code.start_with?('2.')
  end
rescue Errno::ECONNREFUSED
  abort "#{host} では、CoAPのプログラムが動いていません"
end
abort '返事がありません'
