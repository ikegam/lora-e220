# Serial port and E220 helpers shared by all scripts. Ruby standard library only (Linux).
require 'io/console'
require 'securerandom'

class E220
  CONFIG_BAUD = 9600     # config mode (DIP OFF/OFF) is always 9600 8N1
  NORMAL_BAUD = 115_200  # our setting for normal mode (DIP ON/ON)

  # ioctl numbers and modem line bits from Linux asm-generic/ioctls.h, termios.h
  TCSBRK, TIOCMGET, TIOCMSET = 0x5409, 0x5415, 0x5418
  LINES = { dtr: 0x002, rts: 0x004, cts: 0x020, cd: 0x040, ri: 0x080, dsr: 0x100 }.freeze

  def self.ports = Dir.glob('/dev/ttyUSB*').sort
  def self.now = Process.clock_gettime(Process::CLOCK_MONOTONIC)
  def self.hex(str) = str.unpack('C*').map { |b| format('%02x', b) }.join(' ')
  def self.unhex(str) = [str.delete(' ')].pack('H*')
  def self.random(size) = SecureRandom.bytes(size)
  def self.dbm(byte) = byte - 256

  # Binary string from integers. pack alone would silently wrap values over 255.
  def self.bytes(*values)
    bad = values.find { |v| !v.between?(0, 255) }
    raise RangeError, "not a byte: #{bad}" if bad
    values.pack('C*')
  end

  def self.median(values)
    raise ArgumentError, 'median of nothing' if values.empty?
    s = values.sort
    mid = s.size / 2
    s.size.odd? ? s[mid] : (s[mid - 1] + s[mid]) / 2.0
  end

  def self.open(port, baud)
    e = new(port, baud)
    return e unless block_given?
    begin
      yield e
    ensure
      e.close
    end
  end

  def initialize(port, baud)
    @io = File.open(port, File::RDWR | File::NOCTTY | File::NONBLOCK | File::BINARY)
    @io.sync = true
    # stty works on our open descriptor, so the port is not opened and closed a second time
    ok = system('stty', baud.to_s, *%w[raw -echo -iexten cs8 -parenb -cstopb cread clocal -crtscts], in: @io)
    unless ok
      close
      raise IOError, "stty failed: #{port}"
    end
    clear
  end

  def close = @io.close
  def clear = @io.iflush                   # drop received bytes
  def write(str) = @io.write(str)          # sync = true: goes straight to the driver
  def drain = @io.ioctl(TCSBRK, 1)         # wait until everything is sent (tcdrain)

  # Whatever has already arrived, without waiting. '' if nothing.
  def read_now(max = 512)
    data = @io.read_nonblock(max, exception: false)
    data == :wait_readable ? ''.b : data || raise(EOFError, 'port closed')
  end

  # Up to size bytes. Returns early only when all have arrived.
  def read(size, timeout)
    buf = ''.b
    limit = E220.now + timeout
    while buf.bytesize < size && (left = limit - E220.now) > 0
      buf << read_now(size - buf.bytesize) if @io.wait_readable(left)
    end
    buf
  end

  # Send a command and read its fixed-length reply.
  def ask(command, size, timeout)
    clear
    write(command)
    drain
    read(size, timeout)
  end

  # Fixed addressing: 2 address bytes, channel, data.
  def send_to(address, channel, data) = write(E220.bytes(address >> 8, address & 255, channel) + data)

  def line?(name) = modem_bits & LINES.fetch(name) != 0

  def set_lines(dtr:, rts:)
    bits = modem_bits & ~(LINES[:dtr] | LINES[:rts])
    bits |= LINES[:dtr] if dtr
    bits |= LINES[:rts] if rts
    @io.ioctl(TIOCMSET, [bits].pack('i'))
  end

  private

  def modem_bits
    buf = [0].pack('i')
    @io.ioctl(TIOCMGET, buf)
    buf.unpack1('i')
  end
end
