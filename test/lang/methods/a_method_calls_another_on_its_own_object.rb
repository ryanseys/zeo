# A method that calls another method of its own object reaches the body the
# object's class means at that moment, whatever has been overridden, redefined,
# removed or prepended since the program started.
class A
  def early = later(1)
  def go(n) = helper(n) + self.helper(n) + bare
  def bare = hidden(3)
  def deep(n) = n == 0 ? caller(0, 2).map { |l| l[/:\d+:in.*/] } : deep(n - 1)
  def blk(x) = [1, 2].map { |i| helper(i) + x }
  def helper(n) = n * 2
  def ex(o) = o.instance_exec(5) { |v| helper(v) }
  def missing(n) = nope(n)
  def vmissing = nope_v
  def arity = helper
  def later(x) = [:first, x]
  def big(n) = n > 3 ? n * 4611686018427387904 : big(n + 1)
  def opt = with_opt(1)
  def with_opt(a, b = a + 1) = [a, b]
  def rec(n) = n.zero? ? 0 : 1 + rec(n - 1)
  def raiser(n) = n == 0 ? raise("boom") : raiser(n - 1)
  def writer(v)
    self.val = v
    helper(v) if v
  end
  attr_writer :val
  def reassign(a) = pair(a, (a = 9; a))
  def pair(a, b) = [a, b]
  def str(s) = pair(s + "x", s)
  private
  def hidden(n) = n + 100
end
class B < A
  def helper(n) = n * 1000
  def hidden(n) = "b#{n}"
  def go(n) = [super(1), helper(n)] rescue $!.class
end
class C
  def helper(n) = [:c, n]
end
class M < A
  def method_missing(n, *a) = [:mm, n, a]
  def respond_to_missing?(*) = true
end
a = A.new
p a.early, a.go(4), a.deep(3), a.blk(7), a.ex(C.new), a.ex(B.new), a.ex(a)
p B.new.go(2), B.new.blk(1), B.new.bare
%i[vmissing arity].each { |m| begin; a.send(m); rescue => e; p e.class, e.message; end }
begin; a.missing(1); rescue => e; p e.class, e.message; end
p M.new.missing(3), M.new.vmissing
p a.big(1), a.opt, a.rec(5000), a.writer(4), a.writer(nil), a.reassign(1), a.str("q")
begin; a.raiser(3); rescue => e; p e.backtrace.size, e.backtrace.map { |l| l[/:\d+:in.*/] }; end
s = A.new
def s.helper(n) = :single
p s.go(1) rescue p $!.class
p s.blk(1) rescue p $!.class
p a.go(4)
begin; a.rec(10_000_000); rescue SystemStackError => e; p e.class; end
class A
  def later(x) = [:second, x]
end
p a.early
A.define_method(:helper) { |n| n + 0.5 }
p a.go(4), a.blk(1)
A.class_eval { undef_method :hidden }
begin; a.bare; rescue NoMethodError => e; p e.message; end
B.send(:remove_method, :helper)
p B.new.blk(1)
module P; def helper(n) = [:p, super]; end
A.prepend P
p a.blk(1) rescue p $!.class
class D
  def run(x) = work(x)
  def work(x) = [:one, x]
end
p D.new.run(1)
class D
  def work(x) = [:two, x]
end
p D.new.run(1)
module Mix
  def outer(n) = inner(n) + 1
  def inner(n) = n
end
class E1; include Mix; end
class E2; include Mix; def inner(n) = n * 10; end
p E1.new.outer(3), E2.new.outer(3)
class Integer; def tw = helper2(3); def helper2(n) = self * n; end
p 4.tw
class S < Struct.new(:a); def t(n) = u(n); def u(n) = a + n; end
p S.new(3).t(4)
class ER < StandardError; def message = build(2); def build(n) = "m#{n}"; end
begin; raise ER; rescue => e; p e.message; end
tp = []; TracePoint.new(:call) { |t| tp << t.method_id }.enable { D.new.run(2) }
p tp
__END__
[:first, 1]
119
[":8:in 'A#deep'", ":8:in 'A#deep'"]
[9, 11]
[:c, 5]
5000
10
TypeError
[1001, 2001]
"b3"
NameError
"undefined local variable or method 'nope_v' for an instance of A"
ArgumentError
"wrong number of arguments (given 0, expected 1)"
NoMethodError
"undefined method 'nope' for an instance of A"
[:mm, :nope, [3]]
[:mm, :nope_v, []]
18446744073709551616
[1, 2]
5000
8
nil
[1, 9]
["qx", "q"]
5
[":20:in 'A#raiser'", ":20:in 'A#raiser'", ":20:in 'A#raiser'", ":20:in 'A#raiser'", ":51:in '<main>'"]
NoMethodError
NoMethodError
119
SystemStackError
[:second, 1]
112.0
[2.5, 3.5]
"undefined method 'hidden' for an instance of A"
[2.5, 3.5]
TypeError
[:one, 1]
[:two, 1]
4
31
12
7
"m2"
[:run, :work]
