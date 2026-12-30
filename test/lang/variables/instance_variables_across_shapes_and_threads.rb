# Compiled code reads and writes an instance variable in place when the
# object is laid out the way its class says and only one thread runs. Each
# case here fails one of those tests, and each has to answer the same.
class One
  def initialize = @a = 1
  def a = @a
  def a!(v) = @a = v
  def never = @never
  def bump = @a += 1
end

# Wider than its parent, so the inherited methods meet another layout.
class Four < One
  def initialize
    super
    @b = "b"
    @c = 2.5
    @d = nil
  end
  def all = [@a, @b, @c, @d]
end

# Too wide to keep its slots inside the object.
class Wide < Four
  def initialize
    super
    @e = @f = @g = @h = @i = :w
  end
  def rest = [@e, @f, @g, @h, @i]
end

[One, Four, Wide].each do |k|
  o = k.new
  p o.never
  o.bump
  p o.a
  p o.a!("text"), o.a
  p o.a!(nil), o.a
  p o.a!(2**70), o.bump
  o.a!(1.5)
  p o.bump
  p o.a!([o.a]), o.a
end
p Four.new.all, Wide.new.all, Wide.new.rest

# The order of first assignment is what `instance_variables` reports, and
# reading, or assigning again, changes nothing.
class Order
  def go(flag)
    @z = 1 if flag
    @y
    @x = 2
    @y = 3
    @z = 4
    @x = 5
    instance_variables
  end
end
p Order.new.go(true), Order.new.go(false)

o = One.new
o.remove_instance_variable(:@a)
p o.a, o.instance_variables
o.a!(3)
p o.a, o.instance_variables

# A frozen object keeps its value.
o = One.new.freeze
begin
  o.bump
rescue FrozenError => e
  puts e.message.sub(/0x\h+/, "XX")
end
p o.a, o.dup.bump, (o.clone.bump rescue "frozen clone")

# An object that is overwritten while it is being read out.
class Swap
  def initialize(v) = @v = v
  def pair = [@v, (@v = "new"), @v]
  def add = @v + (@v = "tail")
end
p Swap.new("old" * 2).pair, Swap.new("head" * 2).add

# A block, a struct with members ahead of its own variables, a runtime
# subclass, and an eval all reach the same storage.
class One
  def twice = [1, 2].map { |i| @a += i }
  def evil = eval("@a = 9; @a")
end
o = One.new
p o.twice, o.evil, o.a
class Pt < Struct.new(:x, :y)
  def tag!(t) = @t = t
  def tag = [@t, x, y]
end
q = Pt.new(1, "y")
p q.tag, q.tag!(7), q.tag
p Class.new(One) { def initialize = (super; @q = 1) }.new.bump

# From here on there is more than one thread.
o = One.new
4.times.map { |i| Thread.new { 100.times { o.a!(i) } } }.each(&:join)
p (0..3).include?(o.a)
o.a!(0)
o.bump
p o.a, Thread.new { o.bump }.value, o.a
p Four.new.all
p Fiber.new { o.bump }.resume
__END__
nil
2
"text"
"text"
nil
nil
1180591620717411303424
1180591620717411303425
2.5
[2.5]
[2.5]
nil
2
"text"
"text"
nil
nil
1180591620717411303424
1180591620717411303425
2.5
[2.5]
[2.5]
nil
2
"text"
"text"
nil
nil
1180591620717411303424
1180591620717411303425
2.5
[2.5]
[2.5]
[1, "b", 2.5, nil]
[1, "b", 2.5, nil]
[:w, :w, :w, :w, :w]
[:@z, :@x, :@y]
[:@x, :@y, :@z]
nil
[]
3
[:@a]
can't modify frozen One: #<One:XX @a=1>
1
2
"frozen clone"
["oldold", "new", "new"]
"headheadtail"
[2, 4]
9
9
[nil, 1, "y"]
7
[7, 1, "y"]
2
true
1
2
2
[1, "b", 2.5, nil]
3
