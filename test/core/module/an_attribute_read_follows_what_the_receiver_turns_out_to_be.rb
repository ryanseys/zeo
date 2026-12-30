# `node.left` on a receiver nothing is known of is compiled as a test for the
# classes that have such an attribute, and a read in place. Everything the
# test has to notice, at sites that have already answered in place.

class Node
  attr_accessor :val, :nxt
  def initialize(val, nxt = nil)
    @val = val
    @nxt = nxt
  end
end

def val(o) = o.val
def nxt(o) = o.nxt
def put_val(o, v) = o.val = v
def put_nxt(o, v) = o.nxt = v

list = Node.new("a", Node.new("b", Node.new("c")))
p val(list), val(nxt(list)), nxt(nxt(nxt(list)))

# The assignment answers its value, and lets go of the one it replaced.
tail = nxt(list)
p put_nxt(list, nxt(tail)).val, put_nxt(list, tail).equal?(tail), put_nxt(list, nil)
p val(tail), val(nxt(tail))
100.times do |i|
  put_val(list, "v#{i}")
  put_nxt(list, Node.new(i))
end
GC.start
p val(list), val(nxt(list))
put_val(list, val(list))
p val(list)

# Nobody's: nil, a number, a class.
[nil, 3, Node].each do |o|
  val(o)
rescue NoMethodError => e
  puts e.message, e.backtrace_locations.first.lineno
end

# A subclass with room for more, and one that has its own idea.
class Wide < Node
  def initialize(val)
    super
    @a = @b = @c = @d = @e = 1
  end
end
class Loud < Node
  def val = "#{super}!"
  def val=(v)
    super(v * 2)
  end
end
p val(Wide.new("wide")), val(Loud.new("loud"))
loud = Loud.new("x")
p put_val(loud, "y"), val(loud)

# Another class with the attribute somewhere else, and one that computes it.
class Pair
  attr_accessor :key, :val
  def initialize(k, v)
    @key = k
    @val = v
  end
end
class Computed
  def val = 6 * 7
end
p [Node.new(1), Pair.new(2, 3), Computed.new, Wide.new(4), Struct.new(:val).new(5)].map { |o| val(o) }

# An object frozen, or never assigned, or with the variable taken away.
frozen = Node.new(1).freeze
2.times do
  put_val(frozen, 2)
rescue FrozenError => e
  puts e.message.sub(/0x\h+/, "0x")
end
bare = Node.allocate
p val(bare), bare.instance_variables
put_nxt(bare, 1)
put_val(bare, 2)
p bare.instance_variables
bare.remove_instance_variable(:@val)
p val(bare), bare.instance_variables

# One object's own method, a private one, and a new one for the class.
single = Node.new("shared")
p val(single)
def single.val = "its own"
p val(single), val(list)
hidden = Class.new(Node) { private :val }.new(1)
begin
  val(hidden)
rescue NoMethodError => e
  puts e.message[/\Aprivate method 'val' called/]
end
Node.class_eval { define_method(:val) { "defined later" } }
p val(list), val(Wide.new(1))
class Node
  undef_method :nxt
end
begin
  nxt(list)
rescue NoMethodError => e
  puts e.message[/\Aundefined method 'nxt'/]
end
__END__
"a"
"b"
nil
"c"
true
nil
"b"
"c"
"v99"
99
"v99"
private method 'val' called for nil
13
private method 'val' called for an instance of Integer
13
private method 'val' called for class Node
13
"wide"
"loud!"
"y"
"yy!"
[1, 3, 42, 4, 5]
can't modify frozen Node: #<Node:0x @val=1, @nxt=nil>
can't modify frozen Node: #<Node:0x @val=1, @nxt=nil>
nil
[]
[:@nxt, :@val]
nil
[:@nxt]
"shared"
"its own"
"v99"
private method 'val' called
"defined later"
"defined later"
undefined method 'nxt'
