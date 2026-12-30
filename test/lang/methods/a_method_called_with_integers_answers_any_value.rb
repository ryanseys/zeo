# A small method called with integers runs a second body that takes and
# answers them in registers. Everything it can answer, and every way out of
# it, has to look like the ordinary body.
def fib(n) = n < 2 ? n : fib(n - 1) + fib(n - 2)
p fib(20), fib(5.5), (fib("a") rescue $!.class), fib(1)
def sq(a, b) = a * b
p sq(2**40, 2**40), sq(3, 4), sq(3, 4.5), sq("ab", 2), sq([1], 2)
def big(a) = a + 1
p big(2**62), big(2**63 - 1), big(2**63), big(-2**63) , big(1r)
def arr(a) = [a - 1, a]
x = arr(4); GC.start; p x
def str(a) = a > 1 ? "s#{a}" : nil
p str(3), str(1), str(2).upcase
def down(n) = down(n + 1) + 1
2.times { begin; down(0); rescue SystemStackError => e; p e.class; end }
def rz(a) = 10 / a
begin; rz(0); rescue => e; p e.message, e.backtrace_locations.map(&:label), e.backtrace_locations.map(&:lineno); end
def cmp(a, b) = a <=> b
p cmp(1, 2), cmp(1, "x"), cmp(2, 1.0)
def three(a, b, c) = a < b ? c : a - b
p three(1, 2, 3), three(3, 2, 1), three(1, 2, nil), three(1.5, 1, 0)
def early(a)
  return :neg if a < 0
  x = a
  while x > 3
    x -= 3
  end
  x
end
p early(-1), early(10), early(4.5)
def fl(a) = a * 1.5
p fl(3), fl(2**70)
def t(a) = a == 1
p t(1), t(nil), t(1.0)
def m(a) = method(:m).arity + a
p m(1)
tp = []
TracePoint.new(:call, :return) { |t| tp << [t.event, t.method_id, t.lineno] }.enable { fib(2) }
p tp
__END__
6765
9.0
ArgumentError
1
1208925819614629174706176
12
13.5
"abab"
[1, 1]
4611686018427387905
9223372036854775808
9223372036854775809
-9223372036854775807
(2/1)
[3, 4]
"s3"
nil
"S2"
SystemStackError
SystemStackError
"divided by 0"
["Integer#/", "Object#rz", "<main>"]
[16, 16, 17]
-1
nil
1
3
1
nil
0.5
:neg
1
1.5
4.5
1.770887431076117e+21
true
false
true
2
[[:call, :fib, 4], [:call, :fib, 4], [:return, :fib, 4], [:call, :fib, 4], [:return, :fib, 4], [:return, :fib, 4]]
