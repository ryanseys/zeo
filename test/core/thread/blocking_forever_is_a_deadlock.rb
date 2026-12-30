# A wait nothing can end is a `fatal`, and every way to wake a sleeping thread.

def show(label)
  r = yield
  puts "#{label}: #{r.inspect}"
rescue Exception => e
  puts "#{label}: #{e.class}: #{e.message.lines.first.chomp}"
end
Thread.report_on_exception = false

show("deadlock pop") { Queue.new.pop }
show("deadlock join") { t = Thread.new { Thread.stop }; Thread.pass until t.stop?; begin; t.join; ensure; t.kill.join; end }
show("stop only") { Thread.stop }
show("join self") { Thread.current.join }
show("join main") { Thread.new { Thread.main.join }.value }
show("join limit") { t = Thread.new { sleep }; r = t.join(0.01); t.kill; r }
show("join bad") { Thread.new { }.join("x") }
show("join nil obj") { Thread.new { }.join(Object.new) }

# wakeup
t = Thread.new { sleep; :woke }
Thread.pass until t.stop?
t.wakeup
show("wakeup") { t.value }
t = Thread.new { Thread.stop; :ran }
Thread.pass until t.stop?
t.run
show("run") { t.value }
show("wakeup dead") { t.wakeup }
show("sleep neg") { sleep(-1) }
show("sleep str") { sleep("1") }
show("sleep nil") { t = Thread.new { sleep(nil) }; Thread.pass until t.stop?; t.wakeup; t.value }
show("inspect") { t = Thread.new { sleep }; Thread.pass until t.stop?; t.name = "w"; r = t.inspect.gsub(/0x\h+/, "XX"); t.kill; t.join; [r, t.inspect.gsub(/0x\h+/, "XX")] }
__END__
deadlock pop: fatal: No live threads left. Deadlock?
deadlock join: fatal: No live threads left. Deadlock?
stop only: ThreadError: stopping only thread
join self: ThreadError: Target thread must not be current thread
join main: ThreadError: Target thread must not be main thread
join limit: nil
join bad: TypeError: no implicit conversion of String into Float
join nil obj: TypeError: can't convert Object into Float
wakeup: :woke
run: :ran
wakeup dead: ThreadError: killed thread
sleep neg: ArgumentError: time interval must not be negative
sleep str: TypeError: can't convert String into time interval
sleep nil: 0
inspect: ["#<Thread:XX@w core/thread/blocking_forever_is_a_deadlock.rb:33 sleep>", "#<Thread:XX@w core/thread/blocking_forever_is_a_deadlock.rb:33 dead>"]
