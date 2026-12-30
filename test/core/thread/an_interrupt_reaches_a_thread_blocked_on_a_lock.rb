# A raise reaches a thread waiting for a Mutex or a ConditionVariable, and a
# wait takes its Mutex back before the exception leaves it.

def show(label)
  r = yield
  puts "#{label}: #{r.inspect}"
rescue Exception => e
  puts "#{label}: #{e.class}: #{e.message}"
end
Thread.report_on_exception = false

# interruptible lock
m = Mutex.new; m.lock
t = Thread.new { begin; m.lock; :got; rescue => e; e.message; end }
Thread.pass until t.stop?
t.raise("stop waiting")
show("raise into lock") { t.value }
m.unlock

# raise into cv wait re-takes mutex
m = Mutex.new; cv = ConditionVariable.new
t = Thread.new { m.synchronize { begin; cv.wait(m); rescue => e; [e.message, m.owned?]; end } }
Thread.pass until t.stop?
t.raise("cv")
show("raise into wait") { t.value }
__END__
raise into lock: "stop waiting"
raise into wait: ["cv", true]
