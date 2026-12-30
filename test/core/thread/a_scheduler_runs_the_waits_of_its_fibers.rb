# A fiber scheduler: every wait a non-blocking fiber makes goes to a hook of
# the thread's scheduler, which runs another fiber meanwhile. The one here
# writes down what it is asked.
class Turns
  attr_reader :log

  def initialize
    @log = []
    @ready = Thread::Queue.new
    @sleeping = {}
    @blocked = 0
    @thread = Thread.current
  end

  def name(what)
    case what
    when Thread::Mutex, Thread::Queue, Thread::ConditionVariable then what.class.name
    when Thread then "Thread"
    else what.inspect
    end
  end

  def fiber(&block)
    f = Fiber.new(blocking: false, &block)
    f.resume
    f
  end

  def kernel_sleep(duration = nil)
    @log << [:sleep, duration]
    @sleeping[Fiber.current] = Process.clock_gettime(Process::CLOCK_MONOTONIC) + duration if duration
    Fiber.yield
    true
  end

  def block(blocker, timeout = nil)
    @log << [:block, name(blocker), timeout && :timeout]
    @blocked += 1
    @sleeping[Fiber.current] = Process.clock_gettime(Process::CLOCK_MONOTONIC) + timeout if timeout
    Fiber.yield
  ensure
    @blocked -= 1
    @sleeping.delete(Fiber.current)
  end

  def unblock(blocker, fiber)
    @log << [:unblock, name(blocker), Thread.current == @thread]
    @ready << fiber
  end

  def io_wait(io, events, timeout) = raise("not here")

  def fiber_interrupt(fiber, exception) = raise("not here")

  def run
    until @ready.empty? && @sleeping.empty? && @blocked.zero?
      if @sleeping.any? && @ready.empty?
        fiber, at = @sleeping.min_by(&:last)
        left = at - Process.clock_gettime(Process::CLOCK_MONOTONIC)
        if left > 0
          woken = @ready.pop(timeout: left)
          (woken.resume; next) if woken
        end
        @sleeping.delete(fiber)
        fiber.resume
      else
        @ready.pop.resume
      end
    end
  end

  def close = run
end

def scheduled(label)
  scheduler = out = nil
  Thread.new do
    scheduler = Turns.new
    Fiber.set_scheduler(scheduler)
    out = []
    yield out
  end.join
  puts "#{label}: #{out.inspect}"
  scheduler.log.each { |entry| puts "  #{entry.inspect}" }
end

scheduled("sleep") do |out|
  Fiber.schedule { out << 1; sleep(0.05); out << 4 }
  Fiber.schedule { out << 2; sleep(0.01); out << 3 }
end

scheduled("mutex") do |out|
  m = Mutex.new
  2.times do |i|
    Fiber.schedule { m.synchronize { out << [i, :in]; sleep 0.001; out << [i, :out] } }
  end
end

scheduled("queue") do |out|
  q = Queue.new
  Fiber.schedule { out << q.pop; out << q.pop; out << q.pop(timeout: 0.001) }
  Fiber.schedule { q << :a; q << :b }
end

scheduled("closed queue") do |out|
  q = Queue.new
  2.times { Fiber.schedule { out << q.pop } }
  Fiber.schedule { q.close }
end

scheduled("sized queue") do |out|
  q = SizedQueue.new(1)
  Fiber.schedule { 3.times { |i| q << i; out << [:push, i] } }
  Fiber.schedule { 3.times { out << [:pop, q.pop] } }
end

scheduled("condition variable") do |out|
  m = Mutex.new
  cv = ConditionVariable.new
  Fiber.schedule { m.synchronize { out << :waiting; cv.wait(m); out << :woken } }
  Fiber.schedule { m.synchronize { out << :signal; cv.signal } }
end

scheduled("condition variable that times out") do |out|
  m = Mutex.new
  cv = ConditionVariable.new
  Fiber.schedule { m.synchronize { out << cv.wait(m, 0.001).equal?(cv) } }
end

scheduled("mutex sleep") do |out|
  m = Mutex.new
  Fiber.schedule { m.synchronize { out << m.sleep(0.001).class; out << m.owned? } }
end

scheduled("join") do |out|
  gate = Queue.new
  t = Thread.new { gate.pop; :value }
  Fiber.schedule { out << t.value }
  Fiber.schedule { out << :other; gate << 1 }
end

scheduled("join that times out") do |out|
  gate = Queue.new
  t = Thread.new { gate.pop }
  Fiber.schedule { out << t.join(0.001); gate << 1; out << t.join.equal?(t) }
end

scheduled("a blocking fiber waits by itself") do |out|
  Fiber.schedule { Fiber.blocking { sleep 0.001; out << Fiber.current_scheduler } }
  Fiber.new(blocking: true) { sleep 0.001; out << Fiber.current_scheduler }.resume
  sleep 0.001
end

scheduled("enumerator") do |out|
  Fiber.schedule do
    e = Enumerator.new { |y| y << 1; sleep 0.001; y << 2 }
    out << e.next << e.next
  end
  Fiber.schedule { out << :other }
end
__END__
sleep: [1, 2, 3, 4]
  [:sleep, 0.05]
  [:sleep, 0.01]
mutex: [[0, :in], [0, :out], [1, :in], [1, :out]]
  [:sleep, 0.001]
  [:block, "Thread::Mutex", nil]
  [:unblock, "Thread::Mutex", true]
  [:sleep, 0.001]
queue: [:a, :b, nil]
  [:block, "Thread::Queue", nil]
  [:unblock, "Thread::Queue", true]
  [:block, "Thread::Queue", :timeout]
closed queue: [nil, nil]
  [:block, "Thread::Queue", nil]
  [:block, "Thread::Queue", nil]
  [:unblock, "Thread::Queue", true]
  [:unblock, "Thread::Queue", true]
sized queue: [[:push, 0], [:pop, 0], [:push, 1], [:pop, 1], [:push, 2], [:pop, 2]]
  [:block, "Thread::SizedQueue", nil]
  [:unblock, "Thread::SizedQueue", true]
  [:block, "Thread::SizedQueue", nil]
  [:unblock, "Thread::SizedQueue", true]
  [:block, "Thread::SizedQueue", nil]
  [:unblock, "Thread::SizedQueue", true]
  [:block, "Thread::SizedQueue", nil]
  [:unblock, "Thread::SizedQueue", true]
condition variable: [:waiting, :signal, :woken]
  [:sleep, nil]
  [:unblock, "Thread::Mutex", true]
condition variable that times out: [false]
  [:sleep, 0.001]
mutex sleep: [Integer, true]
  [:sleep, 0.001]
join: [:other, :value]
  [:block, "Thread", nil]
  [:unblock, "Thread", false]
join that times out: [nil, true]
  [:block, "Thread", :timeout]
  [:block, "Thread", nil]
  [:unblock, "Thread", false]
a blocking fiber waits by itself: [nil, nil]
enumerator: [1, nil, :other]
  [:sleep, 0.001]
