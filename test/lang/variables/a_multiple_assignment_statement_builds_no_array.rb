# `a, b = b, a` evaluates every value before it writes a target, whatever the
# two lists' lengths, and a raise half way leaves every target alone.
a, b = 1, "two"
a, b = b, a
p a, b
a, b, c = b, a
p a, b, c
a, b = 1.5, :x, (puts "extra"; 3)
p a, b
list = [1, "s", nil]
list[0], list[1], list[2] = list[2], list[0], list[1]
p list
(m, n), o = [1, 2], list
p m, n, o.equal?(list)
m, (n, *o) = "x", ["y", "z", "w"]
p m, n, o
s = "kept"
begin
  s, t = "lost", raise("stop")
rescue => e
  p e.message, s, t
end
@i, $g = $g, @i
@i, $g = [1], { a: 1 }
@i, $g = $g, @i
p @i, $g
x = y = nil
5.times { |k| x, y = "#{k}", x }
p x, y
p((x, y = y, x))
def last(p, q) = (p, q = q, p)
p last(1, 2)
__END__
"two"
1
1
"two"
nil
extra
1.5
:x
[nil, 1, "s"]
1
2
true
"x"
"y"
["z", "w"]
"stop"
"kept"
nil
{a: 1}
[1]
"4"
"3"
["3", "4"]
[2, 1]
