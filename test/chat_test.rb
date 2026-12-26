require_relative 'helper'
require_relative '../lib/lora_chat'

# ばらつきなしのチャット。時刻0に3からのpingを受けている
def chat = LoraChat.new(1, seq: 0xFFFF, random: Struct.new(:rand).new(0.0)).tap { |c| c.heard(3, 0, ping: true) }
def text_ack(seq, from: 3) = LoraPacket.new(kind: :text_ack, from:, to: 1, seq:, unix: 0)

test('chat: 順番に、1つずつ送る') do
  c = chat
  c.say("a\n")
  c.say("b\n")
  same nil, c.next_message(0.5)
  same LoraText.new(from: 1, to: 3, seq: 0xFFFF, text: 'a'), c.next_message(0.7)
  same nil, c.next_message(0.8)
  same nil, c.ack(text_ack(5))
  same nil, c.ack(text_ack(0xFFFF, from: 4))
  same 'a', c.ack(text_ack(0xFFFF)).text
  same nil, c.ack(text_ack(0xFFFF))
  same [0, 'b'], c.next_message(1).to_a.last(2)
end

test('chat: 相手がわかるまで待ち、次のpingに重なる時期は避ける') do
  c = LoraChat.new(1)
  c.say('a')
  same nil, c.next_message(100)
  c.heard(3, 100, ping: true)
  same nil, c.next_message(104)
  ok c.next_message(106.1)
  # メッセージだけを受けた相手にも送る
  c = LoraChat.new(1)
  c.say('a')
  c.heard(7, 0)
  same 7, c.next_message(3.5).to
end

test('chat: 再送は3回まで') do
  c = chat
  c.say('a')
  c.say('b')
  sent = []
  lost = nil
  (10..60).step(0.5) do |now|
    lost ||= c.timeout(now)
    break if lost
    message = c.next_message(now)
    sent << [now, message.seq] if message
  end
  same [4, [0xFFFF]], [sent.size, sent.map(&:last).uniq]
  ok sent.map(&:first).each_cons(2).all? { |a, b| b - a >= 3.5 }
  same 'a', lost.text
  same 'b', c.next_message(100).text
end

test('chat: 重複は1度だけ') do
  c = chat
  message = LoraText.new(from: 3, to: 1, seq: 1, text: 'x')
  same [true, false], Array.new(2) { c.new?(message.dup) }
  ok c.new?(LoraText.new(from: 3, to: 1, seq: 1, text: 'y'))
end

test('chat: 長い行は文字の途中で切らずに分ける。空の行は送らない') do
  c = chat
  c.say("  \n")
  same nil, c.next_message(1)
  c.say("#{'あ' * 41}\e[2J\xFF\n")
  first = c.next_message(1)
  same 'あ' * 40, first.text
  c.ack(text_ack(first.seq))
  same 'あ [2J?', c.next_message(1).text
end
