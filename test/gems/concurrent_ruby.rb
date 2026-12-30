# A future, and an atomic counter four threads share.
require "concurrent"
p Concurrent::Future.execute { 1 + 1 }.value
n = Concurrent::AtomicFixnum.new
4.times.map { Thread.new { 100.times { n.increment } } }.each(&:join)
p n.value
__END__
2
400
