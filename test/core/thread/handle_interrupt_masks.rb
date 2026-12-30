# `Thread.handle_interrupt` defers a raise until its block ends, or until the
# thread blocks.

def show(label)
  r = yield
  puts "#{label}: #{r.inspect}"
rescue Exception => e
  puts "#{label}: #{e.class}: #{e.message}"
end
Thread.report_on_exception = false

q = Queue.new
log = []
q = Queue.new; go = Queue.new
t = Thread.new do
  Thread.handle_interrupt(RuntimeError => :never) do
    begin
      q << 1; go.pop
      log << Thread.pending_interrupt?
      log << :safe
    end
  end
  log << :not_reached
rescue => e
  log << e.message
end
q.pop; t.raise("late"); go << 1; t.join
show("never") { log }

log = []
t = Thread.new do
  Thread.handle_interrupt(RuntimeError => :on_blocking) do
    q << 1
    1000.times { }
    begin; sleep; rescue => e; log << [:in_sleep, e.message]; end
  end
end
q.pop; t.raise("blk"); t.join
show("on_blocking") { log }
show("mask nothing") { Thread.handle_interrupt(RuntimeError => :never) }
show("mask bad") { Thread.handle_interrupt(RuntimeError => :xx) { } }
show("mask type") { Thread.handle_interrupt(1) { } }
__END__
never: [true, :safe, "late"]
on_blocking: [[:in_sleep, "blk"]]
mask nothing: ArgumentError: block is needed.
mask bad: ArgumentError: unknown mask signature
mask type: TypeError: no implicit conversion of Integer into Hash
