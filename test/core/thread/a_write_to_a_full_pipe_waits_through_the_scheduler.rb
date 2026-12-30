# A write that finds no room calls the scheduler's io_wait, and the thread's
# other fibers run until there is some.
class Scheduler
  attr_reader :log

  def initialize
    @log = []
    @waiting = []
  end

  def fiber(&block)
    f = Fiber.new(blocking: false, &block)
    f.resume
    f
  end

  def io_wait(io, events, timeout)
    @log << [:io_wait, io.equal?($w), events, timeout]
    @waiting << [Fiber.current, io, events]
    Fiber.yield
  end

  def scheduler_close
    until @waiting.empty?
      _, writable = IO.select([], @waiting.map { |_, io, _| io }, [], 5)
      raise "never writable" unless writable
      ready, @waiting = @waiting, []
      ready.each { |fiber, _, events| fiber.resume(events) }
    end
  end

  def block(*) = Fiber.yield
  def unblock(*) = nil
  def kernel_sleep(*) = nil
  def fiber_interrupt(*) = nil
end

def fill(io)
  n = 0
  loop { n += io.write_nonblock("x" * 4096) }
rescue IO::WaitWritable
  n
end

r, $w = IO.pipe
$w.sync = true
filled = fill($w)
scheduler = Scheduler.new
order = []

Thread.new do
  Fiber.set_scheduler(scheduler)
  Fiber.schedule { order << [:first, $w.write("a" * 10)] }
  order << :between
  order << :drain
  r.readpartial(filled)
end.join

p order
p scheduler.log
$w.close
p r.read.delete("x")

# A blocking fiber waits for itself.
r, $w = IO.pipe
$w.sync = true
filled = fill($w)
scheduler = Scheduler.new
Thread.new do
  Fiber.set_scheduler(scheduler)
  reader = Thread.new { sleep 0.05; r.readpartial(filled) }
  Fiber.new(blocking: true) { p $w.write("c") }.resume
  reader.value
end.join
p scheduler.log
__END__
[:between, :drain, [:first, 10]]
[[:io_wait, true, 4, nil]]
"aaaaaaaaaa"
1
[]
