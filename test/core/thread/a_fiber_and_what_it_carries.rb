# What `Fiber.new` accepts, and what a fiber owns: its state, its storage, its
# locals, its backtrace and the class it was made as.
def show(label)
  result = yield
  puts "#{label}: #{result.inspect}"
rescue Exception => e
  puts "#{label}: #{e.class}: #{e.message}"
end

show("inspect") { s = ->(f) { f.inspect.sub(/0x\h+ (\S*\/)?/, "XX ") }; f = Fiber.new { [s[f], Fiber.yield].first }; a = s[f]; f.resume; b = s[f]; c = f.resume; [a, b, c, s[f], s[Fiber.current]] }
show("allocate") { f = Fiber.allocate; [(f.resume rescue [$!.class, $!.message]), (f.alive? rescue $!.message)] }
show("new opts") { [Fiber.new(blocking: true) { }.blocking?, Fiber.new { }.blocking?, Fiber.current.blocking?, Fiber.blocking?] }
show("blocking count") { [Fiber.new(blocking: true) { Fiber.blocking? }.resume, Fiber.new { Fiber.blocking? }.resume, Fiber.new { Fiber.blocking { |f| [f.blocking?, Fiber.blocking?] } }.resume] }
show("bad kw") { Fiber.new(foo: 1) { } }
show("argument is ignored") { Fiber.new(1) { 5 }.resume }
show("no block") { Fiber.new }
show("init twice") { Fiber.new { }.send(:initialize) { } }
show("storage") { Fiber[:a] = 1; f = Fiber.new { Fiber[:b] = 2; Fiber[:a] = nil; Fiber.current.storage }; [f.resume, Fiber.current.storage, Fiber[:b]] }
show("storage kw") { [Fiber.new(storage: { z: 1 }) { Fiber.current.storage }.resume, Fiber.new(storage: nil) { Fiber.current.storage }.resume] }
show("storage true") { Fiber.new(storage: true) { Fiber.current.storage }.resume }
show("storage bad") { Fiber.new(storage: 1) { } }
show("storage bad key") { Fiber.new(storage: { "a" => 1 }) { } }
show("storage other") { Fiber.new { }.storage }
show("storage thread") { Thread.new { Fiber[:a] }.value }
show("storage key") { Fiber["a"] }
show("storage key bad") { Fiber[1] }
show("local") { Thread.current[:q] = 1; Fiber.new { [Thread.current[:q], Thread.current[:q] = 2] }.resume + [Thread.current[:q]] }
show("storage key converted") { key = Object.new; def key.to_str = "a"; Fiber[key] }
def deep = Fiber.yield
def trim(lines) = lines&.map { |l| l.sub(/\A.*\//, "") }
show("backtrace") { f = Fiber.new { deep }; a = f.backtrace; f.resume; b = f.backtrace; c = f.backtrace(1, 1); d = f.backtrace_locations.map(&:lineno); f.resume; [a, trim(b), trim(c), d, f.backtrace] }
class F < Fiber; attr_accessor :z; def initialize(z, &b) = (@z = z; super(blocking: true, &b)); end
show("subclass") { f = F.new(3) { Fiber.current.z + 1 }; [f.class, f.blocking?, f.resume, f.inspect[0, 4]] }
show("enum next in fiber") { e = [1, 2].each; f = Fiber.new { [e.next, Fiber.yield(:y), e.next] }; [f.resume, f.resume] }
show("enum other fiber") { e = Enumerator.new { |y| y << 1; Fiber.yield 9; y << 2 }; [e.next, e.next, e.next, (e.next rescue $!.class)] }
show("enum uses fiber") { f = Fiber.new { Fiber.yield 1; 2 }; e = Enumerator.new { |y| y << f.resume; y << f.resume }; [e.next, e.next] }
__END__
inspect: ["#<Fiber:XX a_fiber_and_what_it_carries.rb:10 (created)>", "#<Fiber:XX a_fiber_and_what_it_carries.rb:10 (suspended)>", "#<Fiber:XX a_fiber_and_what_it_carries.rb:10 (resumed)>", "#<Fiber:XX a_fiber_and_what_it_carries.rb:10 (terminated)>", "#<Fiber:XX (resumed)>"]
allocate: [[FiberError, "uninitialized fiber"], "uninitialized fiber"]
new opts: [true, false, true, 1]
blocking count: [1, false, [true, 1]]
bad kw: ArgumentError: unknown keyword: :foo
argument is ignored: 5
no block: ArgumentError: tried to create Proc object without a block
init twice: RuntimeError: cannot initialize twice
storage: [{b: 2}, {a: 1}, nil]
storage kw: [{z: 1}, nil]
storage true: {a: 1}
storage bad: TypeError: storage must be a hash
storage bad key: TypeError: wrong argument type String (expected Symbol)
storage other: ArgumentError: Fiber storage can only be accessed from the Fiber it belongs to
storage thread: 1
storage key: 1
storage key bad: TypeError: 1 is not a symbol nor a string
local: [nil, 2, 1]
storage key converted: 1
backtrace: [[], ["a_fiber_and_what_it_carries.rb:29:in 'Fiber.yield'", "a_fiber_and_what_it_carries.rb:29:in 'Object#deep'", "a_fiber_and_what_it_carries.rb:31:in 'block (2 levels) in <main>'"], ["a_fiber_and_what_it_carries.rb:29:in 'Object#deep'"], [29, 29, 31], []]
subclass: [F, true, 4, "#<F:"]
enum next in fiber: [:y, [1, nil, 2]]
enum other fiber: [1, 9, 2, StopIteration]
enum uses fiber: [1, 2]
