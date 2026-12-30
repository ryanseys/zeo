# A `break` ends the call its block was written at, however many blocks, methods
# and native iterators the block was handed through.
def x; r = [1,2].each { |v| yield v }; [:end, r]; end
p x { break 5 }
def y(&b); r = [1,2].each(&b); [:end, r]; end
p y { break 5 }
def z(&b); r = [1,2].each { |v| b.call(v) }; [:end, r]; end
p z { break 5 }
def w(&b); r = x { |v| b.call(v) }; [:w, r]; end
p w { break 6 }
def v1(&b) = b
begin; v1 { break 1 }.call; rescue LocalJumpError; p $!.message; end
def u; r = [1].each { x { |q| yield q } }; [:u, r]; end
p u { break 7 }
def t; [1].each { |a| [2].each { |b| break b }; p a; break a }; end
p t
class C
  include Enumerable
  def initialize(*a) = @a = a
  def each
    r = @a.each { |x| yield x }
    puts "each finished"
    r
  end
end
c = C.new(1, 2, 3, 4)
p c.first, c.first(2), c.find { |x| x == 2 }, c.include?(3), c.any? { |x| x > 1 }
p c.take_while { |x| x < 3 }, c.each_slice(2) { |x| break x }, c.each_with_index { |x, i| break [x, i] }
class S < C
  def each; @a.each_slice(2) { |x| yield x }; puts "S finished"; end
end
p S.new(1, 2, 3, 4).first, S.new(1, 2, 3, 4).find { |x| x == [3, 4] }
class F < C
  def each; p [:inner, @a.find { |x| yield x; false }]; end
end
p F.new(5, 6).first
def pass(m, *a, &b) = [m, C.new(1, 2, 3).send(m, *a, &b)]
%i[map select each_with_index find inject reverse_each take_while find_index].each do |m|
  p pass(m) { |*x| break [:broke, *x] }
end
p pass(:each_slice, 2) { |x| break x }
p pass(:each_with_object, []) { |x, y| break x }
def r2(&b) = [:r2, [3, 4].map(&b)]
p r2 { |x| break x }
p r2 { |x| next x }
def en; yield 1; yield 2; ensure; [9].each { |x| break }; q; end
def q; [1].each { return 0 }; end
p en { |x| break [:en, x] }
def en2; en { |x| return [:en2, x] }; :no; end
p en2
def en3; [1].each { begin; return 1; ensure; q; [1].each { break }; end }; :no; end
p en3
p [1, 2].each_with_index { |x, i| break x }, (1..).each { |x| break x if x > 3 }, 5.times { |i| break i if i == 2 }
p loop { break 3 }, loop { [1].each { break }; break 4 }
def lp(&b) = [:lp, loop(&b)]
p lp { break 5 }
x = proc { |a| break a }
begin; x.call(1); rescue LocalJumpError => e; p e.message, e.reason, e.exit_value; end
begin; [1].each(&x); rescue LocalJumpError => e; p e.message; end
begin; x.(1); rescue LocalJumpError => e; p e.message; end
begin; x[1]; rescue LocalJumpError => e; p e.message; end
begin; [2].each { |z| x.yield(z) }; rescue LocalJumpError => e; p e.message; end
l = lambda { |a| break a }
p l.call(3), [1, 2].each(&l), [1, 2].map(&l)
s = send(:lambda) { return 7 }
p s.call, send(:lambda) { break 8 }.call
class D
  define_method(:u) { break 4 }
  define_method(:v) { |&k| [1].each { return k.call }; 0 }
  pr = proc { |x| next x }
  define_method(:w, &pr)
  send(:define_method, :y) { return 6 }
  send(:define_method, :z) { break 7 }
  define_singleton_method(:o) { return 8 }
end
d = D.new
p d.u, d.v { 3 }, d.w(1), d.y, d.z, D.o
def dv(d) = (d.v { return :dv }; :no)
p dv(d), d.v { break 11 }
m = Mutex.new
def sy(m, &b) = [:sy, m.synchronize(&b)]
p sy(m) { break 1 }, m.locked?, m.synchronize { break 2 }
def cat; catch(:a) { yield }; :cat; end
p cat { break 5 }
p({a: 1}.each { |k, v| break k }, {a: 1}.map { |k, v| break v }, "ab".each_char { |ch| break ch })
def nest; r = [1].each { |a| [2].each { |b| yield a, b }; :in }; [:nest, r]; end
p nest { |a, b| break [a, b] }
p [3].each { |v| break [4].each { |w| break v + w } }
def su; yield; end
class P1; def m(&b) = [:pm, b ? yield : 0]; end
class P2 < P1; def m = [:cm, super { break 5 }]; end
p P2.new.m
class P3 < P1; def m(&b) = [:cm, super]; end
p P3.new.m { break 9 }
o = Object.new
def o.method_missing(n, *a, &b) = [n, b.call]
p o.foo { break 3 }
p [1, 2, 3].each_slice(2).map { |x| break x }
e = Enumerator.new { |y| y << 1; y << 2; puts "gen done"; 3 }
p e.first, e.each { |v| break v }, e.next, e.lazy.map { |v| v + 1 }.first
p [4, 5].each.with_index(1) { |v, i| break [v, i] }
p (Fiber.new { [1].each { break 5 } }.resume)
at_exit { [1].each { |x| break }; p :exit }
class D
  def self.dsl(n, &b) = define_method(n, &b)
  dsl(:a1) { |x| [1, 2].each { |y| return y if y == x }; :none }
  dsl(:a2) { |x| begin; return x; ensure; [1].each { break } end }
  dsl(:a3) { |x| -> { [1].each { return 9 } }.call + x }
end
p D.new.a1(2), D.new.a1(5), D.new.a2(7), D.new.a3(1)
q1 = send(:lambda) { [1].each { return 3 }; 4 }
p q1.call, q1.call
__END__
5
5
5
6
"break from proc-closure"
7
1
1
1
[1, 2]
2
true
true
[1, 2]
[1, 2]
[1, 0]
[1, 2]
[3, 4]
5
[:broke, 1]
[:broke, 1]
[:broke, 1, 0]
[:broke, 1]
[:broke, 1, 2]
each finished
[:broke, 3]
[:broke, 1]
[:broke, 1]
[1, 2]
1
3
[:r2, [3, 4]]
[:en, 1]
[:en2, 1]
1
1
4
2
3
4
5
"break from proc-closure"
:break
1
"break from proc-closure"
"break from proc-closure"
"break from proc-closure"
"break from proc-closure"
3
[1, 2]
[1, 2]
7
8
4
3
1
6
7
8
:dv
11
1
false
2
5
:a
1
"a"
[1, 2]
7
[:cm, 5]
9
3
[1, 2]
1
1
1
2
[4, 1]
5
2
:none
7
10
3
3
:exit
