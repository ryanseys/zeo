# `Queue` and `SizedQueue`: non-blocking, timed, and closed under a waiter.

def show(label)
  r = yield
  puts "#{label}: #{r.inspect}"
rescue Exception => e
  puts "#{label}: #{e.class}: #{e.message.sub(/0x\h+/, "XX")}"
end
Thread.report_on_exception = false

# queues
sq = SizedQueue.new(1); sq << 1
show("push nonblock") { sq.push(2, true) }
show("push timeout") { sq.push(2, timeout: 0.01) }
show("push both") { sq.push(2, true, timeout: 0.01) }
show("pop timeout") { Queue.new.pop(timeout: 0.01) }
show("pop nonblock") { Queue.new.pop(true) }
show("close wakes") { q = Queue.new; t = Thread.new { q.pop }; Thread.pass until q.num_waiting == 1; q.close; t.value }
show("close pusher") { q = SizedQueue.new(1); q << 1; t = Thread.new { q << 2 }; Thread.pass until q.num_waiting == 1; q.close; t.value }
show("queue freeze") { Queue.new.freeze.inspect.sub(/0x\h+/, "XX") }
show("queue new") { Queue.new(1..3).size }
show("queue new bad") { Queue.new(1) }
__END__
push nonblock: ThreadError: queue full
push timeout: nil
push both: ArgumentError: can't set a timeout if non_block is enabled
pop timeout: nil
pop nonblock: ThreadError: queue empty
close wakes: nil
close pusher: ClosedQueueError: queue closed
queue freeze: TypeError: cannot freeze #<Thread::Queue:XX>
queue new: 3
queue new bad: TypeError: can't convert Integer into Array
