# A class, a subclass or an includer may have a `binding` or a `raise` of its
# own, which a call without a receiver reaches before Kernel's.
class Own
  attr_reader :binding
  def initialize = @binding = [1]
  def go = binding.first
end
p Own.new.go
class Parent
  def go = binding
end
class Child < Parent
  def binding = :child
end
x = 5
p Parent.new.go.class, Child.new.go, binding.local_variable_get(:x)
module Uses
  def go = [binding, [1].map { binding }]
end
class Includer
  include Uses
  attr_reader :binding
end
p Includer.new.go

class Raiser
  def raise(*args, **options) = [:own, args, options]
  def tail = raise(1)
  def branch
    if true then raise 1 end
  end
  def value
    x = raise(1)
    x
  end
  def guarded
    raise 1
  ensure
    2
  end
  def caused = raise(1, cause: nil)
  def middle
    raise 1
    5
  end
  def in_block = [1].map { raise 2 }
end
r = Raiser.new
%i[tail branch value guarded caused middle in_block].each { |m| p [m, r.send(m)] }
class Later < Parent
  def fails = raise(ArgumentError, "x", cause: nil)
end
begin; Later.new.fails; rescue ArgumentError => e; p e, e.cause; end

begin
  begin
    raise "first"
  rescue
    send(:raise, ArgumentError, "second", cause: nil)
  end
rescue => e
  p e, e.cause
end
begin
  send(:raise, ArgumentError, "third", cause: RuntimeError.new("why"))
rescue => e
  p e, e.cause, e.backtrace.size
end
begin; send(:raise, cause: 1); rescue => e; p e; end
begin; Kernel.raise(ArgumentError, "a", [], 1); rescue => e; p e; end
class WithData < StandardError
  def initialize(data = nil, **more) = (@all = [data, more]; super("d"))
  attr_reader :all
end
begin; send(:raise, WithData, a: 1); rescue => e; p e.all; end
begin; raise WithData, a: 1; rescue => e; p e.all; end
begin; raise WithData, a: 1, cause: nil; rescue => e; p e.all; end
__END__
1
Binding
:child
5
[nil, [nil]]
[:tail, [:own, [1], {}]]
[:branch, [:own, [1], {}]]
[:value, [:own, [1], {}]]
[:guarded, [:own, [1], {}]]
[:caused, [:own, [1], {cause: nil}]]
[:middle, 5]
[:in_block, [[:own, [2], {}]]]
#<ArgumentError: x>
nil
#<ArgumentError: second>
nil
#<ArgumentError: third>
#<RuntimeError: why>
1
#<ArgumentError: only cause is given with no arguments>
#<ArgumentError: wrong number of arguments (given 4, expected 0..3)>
[{a: 1}, {}]
[{a: 1}, {}]
[{a: 1}, {}]
