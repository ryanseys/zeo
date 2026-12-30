# A lock several running threads fight over: no update is lost, nobody is
# left waiting once it is free, and a waiter that is killed or interrupted
# hands its turn on.
m = Mutex.new
n = 0
6.times.map { Thread.new { 5_000.times { m.synchronize { n += 1 } } } }.each(&:join)
p n, m.locked?

# Holders that sleep push the others from spinning into a real wait.
order = []
8.times.map { |i| Thread.new { m.synchronize { sleep 0.002; order << i } } }.each(&:join)
p order.sort, m.locked?

# Half the waiters go away while the lock is being passed around.
100.times do
  got = Queue.new
  m.lock
  waiters = 6.times.map { |i| Thread.new { m.synchronize { got << i } } }
  Thread.pass until waiters.all?(&:stop?)
  m.unlock
  waiters.first(3).each(&:kill)
  waiters.each(&:join)
  survivors = Array.new(got.size) { got.pop }
  raise "lost a waiter: #{survivors}" unless (survivors & [3, 4, 5]).size == 3
end
p m.locked?, m.try_lock, m.owned?
__END__
30000
false
[0, 1, 2, 3, 4, 5, 6, 7]
false
false
true
true
