require_relative 'helper'
require_relative '../lib/mailbox'

PEER = ['10.220.0.3', 5683].freeze
def hex(s) = s.b.unpack1('H*')

test('coap: 書いたものを読める') do
  text = 'あ' * 40
  m = Coap.post(text, mid: 0xABCD, id: 0xFFFFFFFF, written: 5, token: "\x01\x02".b)
  back = Coap.decode(m.encode)
  same [:con, '0.02', 0xABCD, "\x01\x02".b, 'msg', 42], [back.type, back.code, back.mid, back.token, back.path, back.format]
  same [0xFFFFFFFF, 5, text], Coap.read_post(back)
  [12, 13, 268, 269, 600].each do |n|
    options = [[n, 'x' * n], [n + 300, '']]
    same options.map { |o, v| [o, v.b] }, Coap.decode(Coap::Message.new(type: :non, code: '0.01', mid: 1, options:).encode).options
  end
end

test('coap: docs/protocol.md の例と同じ') do
  lines = File.readlines("#{ROOT}/docs/protocol.md")
  bytes = ->(s) { lines.find { |l| l.include?(s) }[/(\h\h ){3}.*/].delete(" \n") }
  m = Coap.post('公園', mid: 0xABCD, id: 0x01020304, written: 1_798_254_000)
  same bytes['「公園」)  40'], hex(m.encode)
  same bytes['返事     '], hex(CoapServer.new.receive(PEER, m.encode, 0)[0])
end

test('coap: でたらめなバイト列で止まらない') do
  server = CoapServer.new
  random = Random.new(1)
  whole = Coap.post('hello', mid: 1, id: 2).encode
  20_000.times do |i|
    bytes = i.even? ? random.bytes(random.rand(40)) : whole.dup
    bytes.setbyte(random.rand(bytes.bytesize), random.rand(256)) unless bytes.empty?
    bytes.setbyte(0, bytes.getbyte(0) & 0x3F | 0x40) unless bytes.empty?
    server.receive(PEER, bytes.byteslice(0, 1 + random.rand(40)), i)
  end
end

test('coap: 要求に答える。同じ要求には同じ返事') do
  server = CoapServer.new
  request = Coap.post("公園\e[2J", mid: 7, id: 9, written: 3).encode
  same ['60440007', [9, 3, '公園 [2J']], server.receive(PEER, request, 0).then { |r, p| [hex(r), p] }
  same ['60440007', nil], server.receive(PEER, request, 246).then { |r, p| [hex(r), p] }
  ok server.receive(PEER, request, 247)[1]
  ask = ->(code, path, mid) { Coap.decode(server.receive(PEER, Coap::Message.new(type: :con, code:, mid:, options: path.split('/').map { |p| [11, p] }).encode, 0)[0]) }
  same ['2.05', Coap::RESOURCES, 40], ask['0.01', '.well-known/core', 20].then { |m| [m.code, m.payload, m.format] }
  same %w[4.05 4.04 4.00], [['0.01', 'msg', 21], ['0.01', 'x', 22], ['0.02', 'msg', 23]].map { |a| ask[*a].code }
  same '70000102', hex(server.receive(PEER, "\x40\x00\x01\x02".b, 0)[0])
  same nil, server.receive(PEER, "\x60\x44\x00\x07".b, 0)
end

# ばらつきなしの郵便受け。時刻0に3からのpingを受けている
def mailbox(dir) = Mailbox.new(dir, random: Struct.new(:rand).new(0.0)).tap { |m| m.heard(3, 0, ping: true) }
def taken(request, code = "\x60\x44".b) = code + request.byteslice(2, 2)

test('mailbox: 順番に1つずつ。再起動しても残り、届いたら消える') do
  Dir.mktmpdir do |dir|
    m = mailbox(dir)
    m.say("a\n", 5)
    m.say('い' * 41, 6)
    same nil, m.next_request(1.2)
    to, request, letter = m.next_request(1.4)
    same [3, 'a', nil], [to, letter.text, m.next_request(1.5)]
    same nil, m.answer(2, taken(request), 1.5)
    same :ok, m.answer(3, taken(request), 1.5).first
    m = mailbox(dir)
    same 2, m.size
    same ['い' * 40, 6], m.next_request(1.4)[2].to_a.values_at(3, 2)
  end
end

test('mailbox: 聞こえなければ送らず、聞こえたら続きを送る') do
  Dir.mktmpdir do |dir|
    m = Mailbox.new(dir)
    m.say('a', 0)
    same nil, m.next_request(100)
    m.heard(3, 100, ping: true)
    sent = (100..400).step(0.1).filter_map { |t| m.timeout(t) ? [t, :late] : (r = m.next_request(t)) && [t, r[0]] }
    same [3, 3, 3, :late], sent.map(&:last)
    m.heard(3, 500, ping: true)
    ok m.next_request(502), '聞こえたのに送らない'
  end
end

test('mailbox: 断られたら消し、あとでと言われたら残す') do
  Dir.mktmpdir do |dir|
    m = mailbox(dir)
    %w[a b].each { |t| m.say(t, 0) }
    same :refused, m.answer(3, taken(m.next_request(1.4)[1], "\x60\x80".b), 1.4).first
    same :later, m.answer(3, taken(m.next_request(1.4)[1], "\x70\x00".b), 1.4).first
    same [1, nil], [m.size, m.next_request(1.5)]
    ok !Mailbox.new(dir).tap { |x| 70.times { x.say('x', 0) } }.say('y', 0)
  end
end

test('mailbox: CoAPと従来の形式の両方で来ても、1度だけ。再起動しても覚えている') do
  Dir.mktmpdir do |dir|
    m = mailbox(dir)
    same [true, false, false], [m.new?(3, 'x', id: 0x10001), m.new?(3, 'x', id: 0x10001), m.new?(3, 'x', seq: 1)]
    m = mailbox(dir)
    same [false, true, true, true],
         [m.new?(3, 'x', id: 0x10001), m.new?(3, 'x', id: 0x20001), m.new?(2, 'x', id: 0x10001), m.new?(3, 'y', seq: 1)]
    same [true, true], Array.new(2) { m.new?(3, 'x') }
  end
end

test('mailbox: 遅れた文字には書いた時刻') do
  now = Time.at(1_798_254_000)
  same 'x', Mailbox.dated('x', now.to_i - 59, now)
  same 'x', Mailbox.dated('x', 0, now)
  same "(#{(now - 60).strftime('%H:%M')}に書いた) x", Mailbox.dated('x', now.to_i - 60, now)
  same "(#{(now - 90_000).strftime('%m/%d %H:%M')}に書いた) x", Mailbox.dated('x', now.to_i - 90_000, now)
end
