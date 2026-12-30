# A Mutex is owned by a fiber, not a thread, and one whose owner dies is freed.

def show(label)
  r = yield
  puts "#{label}: #{r.inspect}"
rescue Exception => e
  puts "#{label}: #{e.class}: #{e.message}"
end
Thread.report_on_exception = false

m = Mutex.new
show("recursive") { m.lock; begin; m.lock; ensure; m.unlock; end }
show("fiber lock") { m.lock; begin; Fiber.new { m.lock }.resume; ensure; m.unlock; end }
show("fiber owned") { m.lock; r = Fiber.new { m.owned? }.resume; m.unlock; r }
show("fiber unlock") { m.lock; begin; Fiber.new { m.unlock }.resume; ensure; m.unlock; end }

# a dead thread's mutex is freed
m = Mutex.new
Thread.new { m.lock }.join
show("dead owner") { [m.locked?, m.try_lock] }
m = Mutex.new; q = Queue.new
t = Thread.new { m.lock; q << 1; sleep 0.05 }
q.pop
show("dead owner wait") { m.lock; m.owned? }
show("mutex sleep") { m = Mutex.new; m.lock; r = m.sleep(0.01); [r, m.owned?] }
show("mutex sleep free") { Mutex.new.sleep(0.01) }
__END__
recursive: ThreadError: deadlock; recursive locking
fiber lock: ThreadError: deadlock; lock already owned by another fiber belonging to the same thread
fiber owned: false
fiber unlock: ThreadError: Attempt to unlock a mutex which is locked by another thread/fiber
dead owner: [false, true]
dead owner wait: true
mutex sleep: [nil, true]
mutex sleep free: ThreadError: Attempt to unlock a mutex which is not locked
