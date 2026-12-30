# A thread blocked in a wait answers the backtrace of where it waits, and a
# raise delivered there starts from the same place.
t = Thread.new { begin; sleep; rescue => e; e.backtrace; end }
Thread.pass until t.stop?
t.raise("x"); puts t.value; puts "--"
q = Queue.new
t = Thread.new { begin; q.pop; rescue => e; e.backtrace; end }
Thread.pass until t.stop?
t.raise("x"); puts t.value; puts "--"
m = Mutex.new; m.lock
def lk(m) = m.synchronize { 1 }
t = Thread.new { begin; lk(m); rescue => e; e.backtrace; end }
Thread.pass until t.stop?
t.raise("x"); puts t.value; puts "--"
t = Thread.new { sleep }
Thread.pass until t.stop?
p t.backtrace, t.backtrace(1), t.backtrace(0,1), t.backtrace(0..0), t.backtrace(5), t.backtrace(2)
p t.backtrace_locations&.map(&:to_s)
def me = Thread.current.backtrace
p me, Thread.current.backtrace(1), Thread.current.backtrace(1,1)
p Thread.current.backtrace_locations(0).map(&:to_s)
__END__
core/thread/the_backtrace_of_a_blocked_thread.rb:3:in 'Kernel#sleep'
core/thread/the_backtrace_of_a_blocked_thread.rb:3:in 'block in <main>'
--
core/thread/the_backtrace_of_a_blocked_thread.rb:7:in 'Thread::Queue#pop'
core/thread/the_backtrace_of_a_blocked_thread.rb:7:in 'block in <main>'
--
core/thread/the_backtrace_of_a_blocked_thread.rb:11:in 'Thread::Mutex#synchronize'
core/thread/the_backtrace_of_a_blocked_thread.rb:11:in 'Object#lk'
core/thread/the_backtrace_of_a_blocked_thread.rb:12:in 'block in <main>'
--
["core/thread/the_backtrace_of_a_blocked_thread.rb:15:in 'Kernel#sleep'", "core/thread/the_backtrace_of_a_blocked_thread.rb:15:in 'block in <main>'"]
["core/thread/the_backtrace_of_a_blocked_thread.rb:15:in 'block in <main>'"]
["core/thread/the_backtrace_of_a_blocked_thread.rb:15:in 'Kernel#sleep'"]
["core/thread/the_backtrace_of_a_blocked_thread.rb:15:in 'Kernel#sleep'"]
nil
[]
["core/thread/the_backtrace_of_a_blocked_thread.rb:15:in 'Kernel#sleep'", "core/thread/the_backtrace_of_a_blocked_thread.rb:15:in 'block in <main>'"]
["core/thread/the_backtrace_of_a_blocked_thread.rb:19:in 'Thread#backtrace'", "core/thread/the_backtrace_of_a_blocked_thread.rb:19:in 'Object#me'", "core/thread/the_backtrace_of_a_blocked_thread.rb:20:in '<main>'"]
["core/thread/the_backtrace_of_a_blocked_thread.rb:20:in '<main>'"]
["core/thread/the_backtrace_of_a_blocked_thread.rb:20:in '<main>'"]
["core/thread/the_backtrace_of_a_blocked_thread.rb:21:in 'Thread#backtrace_locations'", "core/thread/the_backtrace_of_a_blocked_thread.rb:21:in '<main>'"]
