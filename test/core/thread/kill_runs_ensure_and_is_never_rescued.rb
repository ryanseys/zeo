# `Thread#kill` and `Thread.exit` unwind through `ensure` and past every
# `rescue`, leaving `$!` as it was, and a killed thread is dead rather than
# failed.

def show(label)
  r = yield
  puts "#{label}: #{r.inspect}"
rescue Exception => e
  puts "#{label}: #{e.class}: #{e.message}"
end
Thread.report_on_exception = false

show("value") { Thread.new { 42 }.value }
show("join raise") { Thread.new { raise "boom" }.join }
show("status dead") { t = Thread.new { }; t.join; [t.status, t.alive?] }
show("status exc") { t = Thread.new { raise "x" }; (t.join rescue 0); [t.status, t.alive?] }

# kill runs ensure, skips rescue, leaves $!
log = []
q = Queue.new
t = Thread.new do
  begin
    q << 1
    sleep
  rescue Exception => e
    log << [:rescued, e.class]
  ensure
    log << [:ensure, $!]
  end
end
q.pop
Thread.pass until t.stop?
t.kill; t.join
show("kill") { [log, t.status, t.value] }

# kill self is immediate
log = []
Thread.new { begin; log << 1; Thread.exit; log << 2; ensure; log << 3; end }.join
show("exit self") { log }
show("kill main") { Thread.main.kill }
show("exit in thread") { Thread.new { exit 3 }.join; :no }
at_exit { puts "at_exit" }
r = Queue.new
Thread.new { begin; r << 1; sleep; ensure; puts "ensure at exit"; end }
r.pop
puts "done"
__END__
value: 42
join raise: RuntimeError: boom
status dead: [false, false]
status exc: [nil, false]
kill: [[[:ensure, nil]], false, nil]
exit self: [1, 3]
kill main: SystemExit: exit
exit in thread: SystemExit: exit
done
at_exit
ensure at exit
