# CoAP (RFC 7252) のうち、文字メッセージに使う分だけ。中身の形は docs/protocol.md。Rust側は e220/src/coap.rs。
# 受けた中身は、近くのだれでも送れるものなので信用しない。壊れていれば nil か 4.xx を返す。
module Coap
  PORT = 5683
  TYPES = %i[con non ack rst].freeze
  URI_HOST, URI_PORT, URI_PATH, CONTENT_FORMAT = 3, 7, 11, 12
  TEXT, LINKS, BINARY = 0, 40, 42
  TEXT_MAX = 120
  RESOURCES = '</msg>;ct="0 42"'

  # code は "2.04" のような文字列。options は [番号, 値] の配列で、番号の小さい順
  Message = Struct.new(:type, :code, :mid, :token, :options, :payload, keyword_init: true) do
    def initialize(token: ''.b, options: [], payload: ''.b, **rest) = super

    def encode
      klass, detail = code.split('.').map(&:to_i)
      head = [1 << 6 | TYPES.index(type) << 4 | token.bytesize, klass << 5 | detail, mid].pack('CCn')
      last = 0
      body = options.map do |number, value|
        delta, value = number - last, value.b
        last = number
        d, dx = Coap.nibble(delta)
        l, lx = Coap.nibble(value.bytesize)
        [d << 4 | l].pack('C') + dx + lx + value
      end.join
      (head + token + body.b + (payload.empty? ? ''.b : "\xFF".b + payload.b)).b
    end

    def values(number) = options.filter_map { |n, v| v if n == number }
    def request? = %i[con non].include?(type) && code.start_with?('0.') && code != '0.00'
    def path = values(URI_PATH).join('/')
    def format = values(CONTENT_FORMAT).first&.each_byte&.reduce(0) { |a, b| a << 8 | b }
  end

  module_function

  def nibble(n)
    return [n, ''.b] if n < 13
    n < 269 ? [13, [n - 13].pack('C')] : [14, [n - 269].pack('n')]
  end

  # 正しいCoAPでなければ nil
  def decode(bytes)
    first, code, mid = bytes.unpack('CCn')
    size = first & 15 if mid
    return unless mid && first >> 6 == 1 && size <= 8 && bytes.bytesize >= 4 + size
    token, rest = bytes.byteslice(4, size), bytes.byteslice(4 + size..).b
    options, number = [], 0
    until rest.empty? || rest.getbyte(0) == 0xFF
      byte = rest.slice!(0, 1).ord
      delta, length = [byte >> 4, byte & 15].map do |n|
        case n
        when 13 then rest.empty? ? (return) : rest.slice!(0, 1).ord + 13
        when 14 then rest.bytesize < 2 ? (return) : rest.slice!(0, 2).unpack1('n') + 269
        when 15 then return
        else n
        end
      end
      return if rest.bytesize < length
      options << [number += delta, rest.slice!(0, length)]
    end
    return if rest.bytesize == 1 # 印だけで中身がない
    Message.new(type: TYPES[first >> 4 & 3], code: format('%d.%02d', code >> 5, code & 31), mid:, token:, options:,
                payload: rest.byteslice(1..) || ''.b)
  end

  # 送ってよい文字。制御文字は空白にする。空、長すぎ、UTF-8でないものは nil
  def printable(bytes)
    text = bytes.dup.force_encoding(Encoding::UTF_8)
    return unless text.valid_encoding?
    text = text.strip
    text.gsub(/[[:cntrl:]]/, ' ') if text.bytesize.between?(1, TEXT_MAX)
  end

  # メッセージを送る要求。id がなければ、ただの文字として送る
  def post(text, mid:, id: nil, written: 0, token: ''.b)
    payload = (id ? [id, written].pack('NN') : ''.b) + text.b
    Message.new(type: :con, code: '0.02', mid:, token:, payload:,
                options: [[URI_PATH, 'msg'], [CONTENT_FORMAT, id ? [BINARY].pack('C') : '']])
  end

  # [id, 書いた時刻, 本文]。受け付けられなければ、返すコード
  def read_post(message)
    case message.format
    when nil, TEXT then id, written, text = nil, 0, message.payload
    when BINARY
      return '4.00' if message.payload.bytesize < 8
      id, written = message.payload.unpack('NN')
      text = message.payload.byteslice(8..)
    else return '4.15'
    end
    text = printable(text) or return '4.00'
    [id, written, text]
  end
end

# 要求に答える側。同じ要求がまた来たら、同じ返事をする
class CoapServer
  LIFETIME = 247 # 同じ番号を同じ要求とみなす時間 (秒、RFC 7252 4.8.2)
  REMEMBER = 32
  KNOWN = [Coap::URI_HOST, Coap::URI_PORT, Coap::URI_PATH].freeze

  def initialize = @recent = []

  # 返すバイト列 (なければ nil) と、新しいメッセージ [id, 書いた時刻, 本文]。要求でなければ nil
  def receive(from, bytes, now)
    m = Coap.decode(bytes) or return
    # 空の要求は「CoAPのping」
    return [reply(m, '0.00', type: :rst).encode, nil] if m.type == :con && !m.request?
    return unless m.request?
    @recent.reject! { |r| now >= r[2] + LIFETIME }
    known = @recent.find { |r| r[0] == from && r[1] == m.mid }
    return [(known[3] if m.type == :con), nil] if known
    code, body, post = answer(m)
    answer = reply(m, code, token: m.token, payload: body || '',
                   options: body ? [[Coap::CONTENT_FORMAT, [Coap::LINKS].pack('C')]] : []).encode
    @recent = [*@recent, [from, m.mid, now, answer]].last(REMEMBER)
    [answer, post]
  end

  private

  def reply(message, code, type: message.type == :con ? :ack : :non, **rest)
    Coap::Message.new(type:, code:, mid: message.mid, **rest)
  end

  def answer(m)
    return ['4.02'] if m.options.any? { |n, _| n.odd? && !KNOWN.include?(n) }
    case [m.path, m.code]
    in ['msg', '0.02']
      post = Coap.read_post(m)
      post.is_a?(String) ? [post] : ['2.04', nil, post]
    in ['.well-known/core', '0.01'] then ['2.05', Coap::RESOURCES]
    in ['msg' | '.well-known/core', _] then ['4.05']
    else ['4.04']
    end
  end
end

# 返事が来るまで送り直す1つの要求。時刻は秒
class CoapExchange
  ACK_TIMEOUT = 3.5 # 往復は約2秒 (SF9)。標準の2秒では、返事と送り直しがぶつかる
  RETRANSMIT = 2

  attr_reader :tries

  def initialize(message, random: Random.new)
    @message = message
    @timeout = ACK_TIMEOUT * (1 + random.rand * 0.5)
    @tries, @next = 0, 0
  end

  def bytes = @message.encode
  def due?(now) = @tries <= RETRANSMIT && now >= @next
  def dead?(now) = @tries > RETRANSMIT && now >= @next

  def sent(now)
    @next = now + @timeout * 2**@tries
    @tries += 1
  end

  # この要求への返事なら Coap::Message。空のackは「返事はあとで」なので、待ち続ける
  def answer(bytes)
    m = Coap.decode(bytes)
    m if m && @tries.positive? && m.mid == @message.mid && (m.type == :rst || m.type == :ack && m.code != '0.00')
  end
end
