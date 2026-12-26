# 全テスト: ruby test/run.rb (ドングルは不要)
$stdout.sync = true
Dir[File.join(__dir__, '*_test.rb')].sort.each { |f| require f }
