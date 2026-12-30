# An operator's answer stays in registers until something needs its address,
# so each of its forms (a number, a promoted bignum, an object) is used here
# in every position that reads it differently.
def ident(x) = x
big = 2**62
a = 3
b = 4.5
s = "ab"
z = nil

# Answers that are operands again, on either side and nested.
p a + 1 + b, (a + b) * (a - b), s + "c" + "d", (s * 2) + (s * a)
p big + big, big + big + 1 - big, (big * 4) - (big * 4), (big * 4) % 7, -big - big - 1
p [a + 1, big * 2, b * 2, s + "x", [1] + [2]]
p({ sum: a + b, key: s + "k", (big * 2) => a - 1 })
p "#{a + 1} #{big * 2} #{b / 2} #{s + s}"

# As a condition, an argument, a receiver, an assigned value.
p((a & 1) ? :odd : :even, (a & 4 == 0) ? 1 : 2, (s + "") ? :yes : :no)
p ident(a * a), ident(big * 2), ident(s + "z"), ident(b - 1)
p (a + 1).to_s, (s + "q").upcase, (big * 2).to_s.size, (b * 2).floor
x = big + big
y = x
x = x + 1
p x, y, x - y
@i = s + "ivar"
@i = @i + "2"
p @i
h = Hash.new(0)
h[:n] += big; h[:n] += big
p h
arr = [1, big, 2.5, "s"]
arr[0] += 1; arr[1] += big; arr[2] += 1; arr[3] += "t"
p arr

# Kept past the statement, and past a collection.
kept = (1..5).map { |i| (s + i.to_s) + (big * i).to_s }
GC.start
p kept

# The boolean answers.
t = a < 4
f = a == b
p t, f, (a <=> b), (s <=> "aa"), (a <=> s), (a == nil), (z == nil), !(a < 4)
p (a < b) & t, (a > b) | f, (a < 4).to_s, [a <= 3, b >= 5]
u = (a < b) == (b > a)
p u

# What raises, with both operands still alive.
begin; (s + "left") + 1; rescue TypeError => e; p e.message; end
begin; (a + 1) + "s"; rescue TypeError => e; p e.message; end
begin; (a + 1) / (a - 3); rescue ZeroDivisionError => e; p e.message; end
begin; (a + 1) < "s"; rescue ArgumentError => e; p e.class; end
begin; z + (s + "right"); rescue NoMethodError => e; p e.message; end

# `and`/`or`, a tail `if` and a return over answers.
def pick(a, b)
  if a > b
    a - b
  elsif a == b
    "same" + a.to_s
  else
    return b * b if b > 100
    a && b + 0.5
  end
end
p pick(5, 2), pick(2, 2), pick(1, 2), pick(1, 2**40), pick("b", "a") rescue p $!.class
p pick(2.5, 1), pick(2.5, 2.5)

class V
  attr_reader :n
  def initialize(n) = @n = n
  def +(o) = V.new(n + o.n)
  def ==(o) = n == o.n
  def <(o) = n < o.n ? "less" : nil
  def coerce(o) = [V.new(o), self]
end
v = V.new(1) + V.new(2) + V.new(3)
p v.n, v == V.new(6), v != V.new(6), (V.new(1) < V.new(2)), (V.new(2) < V.new(1)), (5 + V.new(1)).n
puts "lt" if V.new(1) < V.new(2)
puts "not" unless V.new(2) < V.new(1)

# Accumulating in a loop, over the promotion and back.
acc = 2**60
10.times { acc += acc }
10.times { acc -= acc / 2 }
p acc
i = 0
str = ""
fl = 0.0
while i < 1000
  str = str + "x" if i % 100 == 0
  fl = fl + i * 0.5 - 1
  i = i + 1
end
p str, fl, i
__END__
8.5
-11.25
"abcd"
"ababababab"
9223372036854775808
4611686018427387905
0
2
-9223372036854775809
[4, 9223372036854775808, 9.0, "abx", [1, 2]]
{sum: 7.5, key: "abk", 9223372036854775808 => 2}
"4 9223372036854775808 2.25 abab"
:odd
1
:yes
9
9223372036854775808
"abz"
3.5
"4"
"ABQ"
19
9
9223372036854775809
9223372036854775808
1
"abivar2"
{n: 9223372036854775808}
[2, 9223372036854775808, 3.5, "st"]
["ab14611686018427387904", "ab29223372036854775808", "ab313835058055282163712", "ab418446744073709551616", "ab523058430092136939520"]
true
false
-1
1
nil
false
true
false
true
false
"true"
[true, false]
true
"no implicit conversion of Integer into String"
"String can't be coerced into Integer"
"divided by 0"
ArgumentError
"undefined method '+' for nil"
NoMethodError
1.5
"same2.5"
6
true
false
"less"
nil
6
lt
not
1152921504606846976
"xxxxxxxxxx"
248750.0
1000
