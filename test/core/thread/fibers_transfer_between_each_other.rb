# `#transfer` reaches any fiber from any other, and who may resume, yield to
# or transfer to whom follows from how each fiber was entered.
def show(label)
  result = yield
  puts "#{label}: #{result.inspect}"
rescue Exception => e
  puts "#{label}: #{e.class}: #{e.message}"
end

show("sibling transfer") {
  log = []
  b = nil
  a = Fiber.new { |x| log << [:a, x]; log << [:a2, b.transfer(:to_b)]; :a_done }
  b = Fiber.new { |x| log << [:b, x]; log << [:b2, a.transfer(:to_a)]; :b_done }
  r = a.transfer(1)
  log << r
  log << [a.alive?, b.alive?]
  log }
show("manager") {
  log = []; manager = nil
  worker = Fiber.new { |w| log << w; manager.transfer(w.capitalize) }
  manager = Fiber.new { r = worker.transfer("something"); log << r
    log << (worker.resume rescue $!.message); Fiber.yield 1; log << :fin }
  log << manager.resume
  log << (manager.transfer rescue $!.message)
  log << manager.resume.class
  log }
show("resume self") { Fiber.new { Fiber.current.resume }.resume }
show("resume dead") { f = Fiber.new { }; f.resume; f.resume }
show("double") { f = nil; g = nil; f = Fiber.new { g.resume }; g = Fiber.new { f.resume }; f.resume }
show("resume root") { r = Fiber.current; Fiber.new { r.resume }.resume }
show("transfer root from resumed") { r = Fiber.current; Fiber.new { r.transfer(5) }.resume }
show("transfer root") { r = Fiber.current; Fiber.new { r.transfer(5) }.transfer }
show("transfer dead") { f = Fiber.new { }; f.resume; f.transfer }
show("transfer self") { Fiber.current.transfer(1, 2) }
show("yield transferred") { Fiber.new { Fiber.yield }.transfer }
show("yield root") { Fiber.yield 1 }
show("resume transferring") { r = Fiber.current; f = Fiber.new { r.transfer(1) }; f.transfer; f.resume }
show("by resuming") { f = nil; f = Fiber.new { Fiber.new { f.inspect.sub(/0x\h+ (\S*\/)?/, "XX ") }.resume }; f.resume }
show("nested") { Fiber.new { Fiber.new { Fiber.yield 1; 2 }.then { |g| [g.resume, g.resume, Fiber.yield(3)] } }.then { |f| [f.resume, f.resume(4)] } }
show("cross") { f = Fiber.new { }; Thread.new { begin; f.resume; rescue => e; e.message; end }.value }
__END__
sibling transfer: [[:a, 1], [:b, :to_b], [:a2, :to_a], :a_done, [false, true]]
manager: ["something", "Something", "attempt to resume a transferring fiber", 1, "attempt to transfer to a yielding fiber", :fin, Array]
resume self: FiberError: attempt to resume the current fiber
resume dead: FiberError: attempt to resume a terminated fiber
double: FiberError: attempt to resume a resumed fiber (double resume)
resume root: FiberError: attempt to resume a resuming fiber
transfer root from resumed: FiberError: attempt to transfer to a resuming fiber
transfer root: 5
transfer dead: FiberError: dead fiber called
transfer self: [1, 2]
yield transferred: FiberError: attempt to yield on a not resumed fiber
yield root: FiberError: attempt to yield on a not resumed fiber
resume transferring: FiberError: attempt to resume a transferring fiber
by resuming: "#<Fiber:XX fibers_transfer_between_each_other.rb:39 (suspended by resuming)>"
nested: [3, [1, 2, 4]]
cross: "fiber called across threads"
