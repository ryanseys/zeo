# How a fiber ends: a jump out of its block, `#raise`, `#kill`, `exit` and an
# exception nobody rescues, and what the fiber waiting for it sees.
def show(label)
  result = yield
  puts "#{label}: #{result.inspect}"
rescue Exception => e
  puts "#{label}: #{e.class}: #{e.message}"
end

show("break") { Fiber.new { break 1 }.resume }
show("return") { f = proc { return 1 }; Fiber.new(&f).resume }
show("throw") { catch(:x) { Fiber.new { throw :x, 1 }.resume } }
show("next") { Fiber.new { next 7 }.resume }
show("raise unborn") { Fiber.new { }.raise "x" }
show("raise") { f = Fiber.new { begin; Fiber.yield 1; rescue => e; [e.class, e.message, e.cause]; end }; f.resume; f.raise(ArgumentError, "bad", cause: IOError.new("c")) }
show("raise out") { f = Fiber.new { Fiber.yield 1 }; f.resume; f.raise }
show("raise dead") { f = Fiber.new { }; f.resume; f.raise "x" }
show("raise resuming") { f = nil; g = nil
  f = Fiber.new { g = Fiber.new { begin; Fiber.yield 1; rescue => e; e.message; end }; g.resume; x = g.resume; x }
  f.resume; f.alive? }
show("raise self") { Fiber.current.raise "me" }
show("raise transferred") { r = Fiber.current; f = Fiber.new { begin; r.transfer(1); rescue => e; e.message; end }; f.transfer; f.raise "t" }
show("raise int") { f = Fiber.new { Fiber.yield }; f.resume; f.raise 1 }
show("kill") { log = []; f = Fiber.new { begin; Fiber.yield 1; rescue Exception; log << :no; ensure; log << [:ensure, $!]; end; log << :no2 }
  f.resume; log << f.kill.equal?(f); log << f.alive?; log << f.kill.inspect[0,3]; log }
show("kill unborn") { f = Fiber.new { }; f.kill; [f.alive?, (f.resume rescue $!.message)] }
show("kill self") { log = []; f = Fiber.new { begin; Fiber.current.kill; log << 1; ensure; log << 2; end; 3 }; [f.resume, log, f.alive?] }
show("kill yields in ensure") { f = Fiber.new { begin; Fiber.yield 1; ensure; Fiber.yield 2; end; 3 }; f.resume; f.kill; [f.alive?, f.resume, f.alive?] }
show("uncaught") { Fiber.new { raise "u" }.resume }
show("exit in fiber") { Fiber.new { exit 2 }.resume }
show("ensure not run") { f = Fiber.new { begin; Fiber.yield; ensure; puts "never"; end }; f.resume; f = nil; GC.start; 1 }
show("Thread.exit in fiber") { Thread.new { Fiber.new { begin; Thread.exit; ensure; puts "ens"; end }.resume; puts "no" }.value }
__END__
break: LocalJumpError: break from proc-closure
return: LocalJumpError: unexpected return
throw: UncaughtThrowError: uncaught throw :x
next: 7
raise unborn: FiberError: cannot raise exception on unborn fiber
raise: [ArgumentError, "bad", #<IOError: c>]
raise out: RuntimeError: 
raise dead: FiberError: attempt to resume a terminated fiber
raise resuming: false
raise self: RuntimeError: me
raise transferred: "t"
raise int: TypeError: exception class/object expected
kill: [[:ensure, nil], true, false, "fal"]
kill unborn: [false, "attempt to resume a terminated fiber"]
kill self: [nil, [2], false]
kill yields in ensure: [true, nil, false]
uncaught: RuntimeError: u
exit in fiber: SystemExit: exit
ensure not run: 1
ens
Thread.exit in fiber: nil
