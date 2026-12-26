# 家側で、文字メッセージを預かって届ける。送る順番と時期、重複の判定、ファイルへの保存。通信はしない。時刻は秒。
require 'fileutils'
require 'securerandom'
require_relative 'coap'
require_relative 'lora_chat'

class Mailbox
  MAX = 64        # 預かる数
  REMEMBER = 64   # 重複の判定に使う、受信ずみメッセージの数
  IN_RANGE = 8.0  # 最後に聞こえてから、これだけの間は届くとみなす (Tab5のpingは5秒ごと)
  GAP = 1.3       # pingの後にすぐ送ってくる、Tab5のメッセージを先に通す
  JITTER = 0.6
  LATE = 60       # 書いてからこれより遅れて届いたら、書いた時刻を付ける

  Letter = Struct.new(:id, :to, :written, :text)

  attr_reader :peer

  def initialize(dir, random: Random.new)
    @random = random
    @outbox_file, @inbox_file = %w[outbox.tsv inbox.tsv].map { |n| File.join(dir, n) }
    @waiting = load(@outbox_file, 4).map { |id, to, written, text| Letter.new(id.to_i(16), to.to_i, written.to_i, text) }
    @seen = load(@inbox_file, 4).map { |from, id, seq, text| [from.to_i, (id.to_i(16) unless id.empty?), seq.to_i, text] }
    @heard, @gave_up = {}, {}
    @ready = 0
    @mid = SecureRandom.random_number(0x10000)
  end

  def size = @waiting.size

  # 打った1行を、入る長さに分けて預かる。宛先は最後にpingを受けた相手。まだいなければ0で、最初に聞こえた相手になる。
  # いっぱいで預かれなければ false
  def say(line, written)
    parts = LoraChat.split(line)
    return false if @waiting.size + parts.size > MAX
    parts.each { |text| @waiting << Letter.new(SecureRandom.random_number(1 << 32), peer || 0, written, text) }
    save_outbox if parts.any?
    true
  end

  # その番号から正しいものを受けた。返信はこの直後に送られる
  def heard(from, now, ping: false)
    @heard[from] = now
    @ready = [@ready, now + GAP + @random.rand * JITTER].max
    return unless ping
    @peer, @last_ping = from, now
    @waiting.each { |l| l.to = from if l.to.zero? }
  end

  # いま送るもの [宛先, バイト列, Letter]。なければ nil
  def next_request(now)
    letter = @waiting.first
    return if letter.nil? || now < @ready
    since_ping = now - @last_ping if @last_ping
    return if since_ping&.between?(LoraChat::SLOT, LoraChat::SILENT) # 次のpingに重なる
    unless @exchange
      heard = @heard[letter.to]
      return unless heard && now < heard + IN_RANGE && heard > @gave_up.fetch(letter.to, -Float::INFINITY)
      @mid = (@mid + 1) & 0xFFFF
      @exchange = CoapExchange.new(Coap.post(letter.text, mid: @mid, id: letter.id, written: letter.written), random: @random)
    end
    return unless @exchange.due?(now)
    @exchange.sent(now)
    [letter.to, @exchange.bytes, letter]
  end

  # 送信中のメッセージへの返事なら [:ok か :refused か :later, Letter]
  def answer(from, bytes, now)
    letter = @waiting.first
    return unless @exchange && from == letter.to && (m = @exchange.answer(bytes))
    result = m.type == :rst ? :later : { '2' => :ok, '4' => :refused }.fetch(m.code[0], :later)
    @exchange = nil
    if result == :later
      @gave_up[letter.to] = now
    else
      @waiting.shift
      save_outbox
    end
    [result, letter]
  end

  # 返事がないまま送り直しも終わったら、その Letter を返す。次に相手が聞こえるまで待つ
  def timeout(now)
    return unless @exchange&.dead?(now)
    @exchange = nil
    @gave_up[@waiting.first.to] = now
    @waiting.first
  end

  # 初めて受けたメッセージなら true。従来のTEXTで来るときの連番は、id の下位16ビット。両方で来ても1度だけにする
  def new?(from, text, id: nil, seq: nil)
    seq ||= id & 0xFFFF if id
    return true unless seq # ほかのプログラムからの、id のない文字
    known = @seen.any? { |f, i, s, t| [f, s, t] == [from, seq, text] && (i.nil? || id.nil? || i == id) }
    return false if known
    @seen = [*@seen, [from, id, seq, text]].last(REMEMBER)
    save(@inbox_file, @seen.map { |f, i, s, t| [f, (i && format('%08x', i)), s, t] })
    true
  end

  # 遅れて届いた文字に、書いた時刻を付ける
  def self.dated(text, written, now)
    return text if written.zero? || now.to_i - written < LATE
    at = Time.at(written)
    "(#{at.strftime(now.to_i - written < 12 * 3600 ? '%H:%M' : '%m/%d %H:%M')}に書いた) #{text}"
  end

  private

  def save_outbox = save(@outbox_file, @waiting.map { |l| [format('%08x', l.id), l.to, l.written, l.text] })

  # 途中で止まっても、前のものか新しいもののどちらかが残る
  def save(path, rows)
    FileUtils.mkdir_p(File.dirname(path))
    File.open("#{path}.new", 'w') do |f|
      rows.each { |r| f.puts r.join("\t") }
      f.fsync
    end
    File.rename("#{path}.new", path)
  end

  def load(path, columns)
    File.readlines(path, chomp: true, encoding: 'UTF-8').map { |l| l.scrub('?').split("\t", columns) }.select { |r| r.size == columns }
  rescue Errno::ENOENT
    []
  end
end
