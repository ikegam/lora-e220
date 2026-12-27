# 小さなテスト用の道具 (minitestは標準では入っていないので使わない)
require 'tmpdir'
ROOT = File.expand_path('..', __dir__)
REPO = File.expand_path('../..', ROOT)

module Check
  @passed = @failed = 0
  class << self
    attr_reader :passed, :failed

    def run(name)
      yield
      @passed += 1
    rescue StandardError => e
      @failed += 1
      puts "失敗: #{name}\n  #{e.message}\n  #{e.backtrace.grep(/test/).first(2).join("\n  ")}"
    end
  end
end

def test(name, &) = Check.run(name, &)
def ok(value, message = '真ではない') = value || raise(message)
def same(want, got) = want == got || raise("期待 #{want.inspect}\n  実際 #{got.inspect}")
def near(want, got, within) = (want - got).abs <= within || raise("期待 #{want}±#{within}、実際 #{got}")

def wait_for(seconds = 6)
  limit = Process.clock_gettime(Process::CLOCK_MONOTONIC) + seconds
  until (value = yield)
    raise '時間切れ' if Process.clock_gettime(Process::CLOCK_MONOTONIC) > limit
    sleep 0.02
  end
  value
end

at_exit do
  next if $!
  puts "#{Check.passed}件成功、#{Check.failed}件失敗"
  exit!(1) if Check.failed > 0
end
