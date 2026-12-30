# A class's method taking integers answers the same on a subclass, under a
# singleton override and after a reopen, and keeps its place in a backtrace.
class T
  attr_accessor :depth
  def initialize; @depth = 0; end
  def fib(n)
    if n < 2
      n
    else
      fib(n - 1) + fib(n - 2)
    end
  end
  def go(n) = self.fib(n)
  def lvl(n)
    @depth = n if n > @depth
    n > 5 ? nil : [n, lvl(n + 1)]
  end
  def boom(n) = n > 2 ? raise("deep #{n}") : boom(n + 1)
end
class U < T
  def fib(n) = n > 90 ? "u" : super
end
t = T.new
p t.fib(20), t.go(10), t.lvl(0), t.depth, t.fib(3.5)
u = U.new
p u.fib(91), u.fib(12), u.go(15)
begin; t.boom(0); rescue => e; p e.message, e.backtrace.map { |l| l[/:\d+:in.*/] }; end
x = 5
r = t.fib((x = 7; x)) + t.fib(x)
p r
def t.fib(n) = 1000
p t.fib(5), t.go(5)
class T; def fib(n) = -n; end
p T.new.fib(5), T.new.go(6)
big = 2**62
def add(a, b) = (a + b) * (a - b) + (a + b)
p add(big, big), add(big, -big), add(2**40, 3), add(1, 2)
def keep(a) = [a + a, a * a, a - 1]
k = 5.times.map { |i| keep(2**62 - 1 + i % 2) }
GC.start
p k
def dm(a, b) = [a / b, a % b]
p dm(-2**63, -1), dm(7, -2)
__END__
6765
55
[0, [1, [2, [3, [4, [5, nil]]]]]]
6
3.5
"u"
144
610
"deep 3"
[":18:in 'T#boom'", ":18:in 'T#boom'", ":18:in 'T#boom'", ":18:in 'T#boom'", ":27:in '<main>'"]
26
1000
1000
-5
-6
9223372036854775808
0
1208925819615728686333946
0
[[9223372036854775806, 21267647932558653957237540927630737409, 4611686018427387902], [9223372036854775808, 21267647932558653966460912964485513216, 4611686018427387903], [9223372036854775806, 21267647932558653957237540927630737409, 4611686018427387902], [9223372036854775808, 21267647932558653966460912964485513216, 4611686018427387903], [9223372036854775806, 21267647932558653957237540927630737409, 4611686018427387902]]
[9223372036854775808, 0]
[-4, -1]
