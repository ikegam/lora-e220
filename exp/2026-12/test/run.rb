# 全テスト: ruby test/run.rb (ドングルは不要)。待ち時間が多いので、ファイルごとに同時に動かす
require 'open3'
results = Dir[File.join(__dir__, '*_test.rb')].sort.map { |f| Thread.new { Open3.capture2e('ruby', f) } }.map(&:value)
puts results.map(&:first).join.lines.grep_v(/件成功/)
counts = results.map { |out, _| out[/(\d+)件成功、(\d+)件失敗/] ? [$1.to_i, $2.to_i] : [0, 1] }
puts format('%d件成功、%d件失敗', *counts.transpose.map(&:sum))
exit results.all? { |_, status| status.success? }
