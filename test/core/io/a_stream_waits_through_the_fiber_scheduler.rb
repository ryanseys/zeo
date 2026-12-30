# With a fiber scheduler, a stream that is not ready asks the scheduler to
# wait, and an answer of nothing is a timeout. A ready stream asks nothing.
Warning[:experimental] = false # Ruby offers the scheduler an IO::Buffer

class Recorder
  attr_reader :waits

  def initialize = @waits = []
  def block(*) = Fiber.yield
  def unblock(*) = nil
  def kernel_sleep(*) = nil
  def fiber_interrupt(*) = nil
  def fiber(&) = Fiber.new(blocking: false, &).tap(&:resume)

  def io_wait(io, events, timeout)
    @waits << [io, events, timeout]
    Fiber.yield
  end
end

def attempt
  p yield
rescue IO::TimeoutError => e
  p [e.class, e.message]
end

Thread.new do
  Fiber.set_scheduler(scheduler = Recorder.new)
  r, w = IO.pipe
  names = { r => :r, w => :w }
  waited = lambda do
    p(scheduler.waits.map { |io, *rest| [names[io], *rest] })
    scheduler.waits.clear
  end

  reader = Fiber.schedule { attempt { r.gets } }
  waited.call
  w << "line\n"
  reader.resume(IO::READABLE)

  # The scheduler is not told the stream's own timeout.
  r.timeout = 5
  [false, nil].each do |nothing|
    reader = Fiber.schedule { attempt { r.readpartial(10) } }
    waited.call
    reader.resume(nothing)
  end

  waiter = Fiber.schedule do
    p r.wait_readable(2)
    p r.wait(3).equal?(r)
    p r.wait(IO::READABLE | IO::WRITABLE, 4)
  end
  waiter.resume(false)
  waiter.resume(IO::READABLE)
  waiter.resume(IO::READABLE)
  waited.call

  w.sync = true
  writer = Fiber.schedule { attempt { w.write("y" * 100_000) } }
  waited.call
  nil until r.read_nonblock(65_536, exception: false) == :wait_readable
  writer.resume(IO::WRITABLE)
  p writer.alive?
end.join

__END__
[[:r, 1, nil]]
"line\n"
[[:r, 1, nil]]
[IO::TimeoutError, "Blocking operation timed out!"]
[[:r, 1, nil]]
[IO::TimeoutError, "Blocking operation timed out!"]
nil
true
1
[[:r, 1, 2], [:r, 1, 3], [:r, 5, 4]]
[[:w, 4, nil]]
100000
false
