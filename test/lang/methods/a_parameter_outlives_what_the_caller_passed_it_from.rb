# A parameter the body never assigns is read where the caller keeps it. What
# the caller passed it FROM -- an instance variable, a global, an array
# element, a captured local -- can be overwritten during the call, and the
# parameter still has to name the value it was given.
def fresh(s) = "#{s} #{s.size}"
def churn = Array.new(50) { |i| fresh("churn #{i}") }

class Holder
  def initialize(v) = @v = v
  def go = keep(@v)
  def keep(q)
    @v = nil
    churn
    q
  end
end
p Holder.new(fresh("ivar")).go

$g = fresh("global")
def global(v)
  $g = nil
  churn
  v
end
p global($g)

def element(v, from)
  from.clear
  churn
  v
end
list = [fresh("element")]
p element(list[0], list)
list = [fresh("splat"), list]
p element(*list)

def around(a, b)
  yield
  churn
  [a, b]
end
x = fresh("captured")
p around(x, x) { x = nil }

# Handed on, answered, and stored: each takes a count of its own.
def same(v) = v
s = same(same(fresh("nested")))
churn
s << "!"
p s
def store(v) = @kept = v
store(fresh("stored"))
churn
p @kept

# Every other way in to the same body.
p method(:same).call(fresh("method"))
p send(:same, fresh("send"))
p [fresh("symbol")].map(&method(:same))
p Thread.new(fresh("thread")) { |v| same(v) }.value
p Fiber.new { |v| same(v) }.resume(fresh("fiber"))

# A default, a keyword and a rest see the parameters before them.
def shapes(a, b = a, *r, k: b, **o) = [a, b, r, k, o]
p shapes(fresh("a"))
p shapes(fresh("a"), 2, 3, k: 4, z: 5)

# An assigned one gets its own storage, and the caller's is untouched.
def assigned(v)
  v = v + "?"
  v << "!"
  v
end
o = fresh("mine")
p assigned(o), o
def or_assigned(v) = (v ||= fresh("default"))
p or_assigned(nil), or_assigned(1)
def by_multi(a, b) = ((a, b = b, a); [a, b])
p by_multi(1, 2)
def by_rescue(e)
  raise "boom"
rescue => e
  e.message
end
p by_rescue(1)
def by_for(i, n) = ((for i in 1..n do end); i)
p by_for(9, 3)
def by_match(v) = (({ v: 7 } => { v: }); v)
p by_match(1)
def by_named_group(y) = (/(?<y>\d+)/ =~ "a12"; y)
p by_named_group(1)
def by_binding(v) = (binding.local_variable_set(:v, 5); v)
p by_binding(1)
def by_eval(v) = (eval("v = 6"); v)
p by_eval(1)

# An exception and an early return leave the caller's count alone.
def raises(v) = raise(ArgumentError, v)
m = fresh("message")
3.times { raises(m) rescue p $!.message }
def early(v) = [1, 2].each { |i| return v if i == 2 }
p early(m), m

# `super` with no arguments passes the parameters on.
class Up; def hi(a, b: a) = [a, b]; end
class Down < Up; def hi(a, b: 3) = super; end
p Down.new.hi(fresh("up"))

# A block parameter of the same name is a different variable, also where the
# loop is compiled in place.
def shadowed(n)
  n.times { |n| p n }
  [7].each { |n| p n }
  1.upto(2) { |i; n| n = i }
  n
end
p shadowed(2)
__END__
"ivar 4"
"global 6"
"element 7"
"splat 5"
["captured 8", "captured 8"]
"nested 6!"
"stored 6"
"method 6"
"send 4"
["symbol 6"]
"thread 6"
"fiber 5"
["a 1", "a 1", [], "a 1", {}]
["a 1", 2, [3], 4, {z: 5}]
"mine 4?!"
"mine 4"
"default 7"
1
[2, 1]
"boom"
3
7
"12"
5
6
"message 7"
"message 7"
"message 7"
"message 7"
"message 7"
["up 2", 3]
0
1
7
2
