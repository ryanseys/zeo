# `Fiber.set_scheduler`: what it accepts, who sees the scheduler, and when it
# is closed.
class Quiet
  def initialize(name) = @name = name
  def block(*) = Fiber.yield
  def unblock(*) = nil
  def kernel_sleep(*) = (puts "#{@name}: sleep"; true)
  def io_wait(*) = nil
  def fiber_interrupt(*) = nil
  def fiber(&b) = Fiber.new(blocking: false, &b).tap(&:resume)
  def close = puts("#{@name}: close, still set: #{Fiber.scheduler.equal?(self)}")
end

class Closes < Quiet
  def scheduler_close = puts("#{@name}: scheduler_close")
end

def try
  p yield
rescue Exception => e
  puts "#{e.class}: #{e.message}"
end

%i[block unblock kernel_sleep io_wait fiber_interrupt].each do |hook|
  s = Quiet.new("x")
  s.singleton_class.undef_method(hook)
  try { Fiber.set_scheduler(s) }
end
try { Fiber.set_scheduler(1) }
try { Fiber.schedule { } }
try { Fiber.set_scheduler(nil) }
try { [Fiber.scheduler, Fiber.current_scheduler] }

Thread.new do
  a = Quiet.new("a")
  try { Fiber.set_scheduler(a).equal?(a) }
  try { [Fiber.scheduler.equal?(a), Fiber.current_scheduler] }
  Fiber.schedule { try { Fiber.current_scheduler.equal?(a) } }
  try { Thread.new { Fiber.scheduler }.value }
  Fiber.set_scheduler(Closes.new("b"))
  Fiber.set_scheduler(nil)
  try { Fiber.scheduler }
  Fiber.set_scheduler(Quiet.new("c"))
  puts "the thread ends"
end.join

t = Thread.new do
  Thread.current.report_on_exception = false
  s = Quiet.new("d")
  def s.close = raise("from close")
  Fiber.set_scheduler(s)
  1
end
try { t.value }

t = Thread.new do
  Thread.current.report_on_exception = false
  s = Quiet.new("e")
  def s.kernel_sleep(*) = raise("from kernel_sleep")
  def s.block(*) = raise("from block")
  Fiber.set_scheduler(s)
  Fiber.schedule { try { sleep 1 } }
  Fiber.schedule { try { Queue.new.pop } }
  m = Mutex.new
  m.lock
  Fiber.schedule { try { m.lock } }
  m.unlock
  try { m.synchronize { :free } }
end
try { t.value }

Thread.new do
  Fiber.set_scheduler(Quiet.new("f"))
  Fiber.schedule do
    pid = fork { p Fiber.scheduler, Fiber.current.blocking?, Fiber.blocking? }
    Fiber.blocking { Process.wait(pid) }
  end
  p Fiber.scheduler.class
end.join

at_exit { puts "at_exit" }
Fiber.set_scheduler(Quiet.new("main"))
puts "the program ends"
__END__
ArgumentError: Scheduler must implement #block
ArgumentError: Scheduler must implement #unblock
ArgumentError: Scheduler must implement #kernel_sleep
ArgumentError: Scheduler must implement #io_wait
ArgumentError: Scheduler must implement #fiber_interrupt
ArgumentError: Scheduler must implement #block
RuntimeError: No scheduler is available!
nil
[nil, nil]
true
[true, nil]
true
nil
a: close, still set: true
b: scheduler_close
nil
the thread ends
c: close, still set: true
RuntimeError: from close
RuntimeError: from kernel_sleep
RuntimeError: from block
RuntimeError: from block
:free
e: close, still set: true
:free
nil
true
1
Quiet
f: close, still set: true
the program ends
main: close, still set: true
at_exit
