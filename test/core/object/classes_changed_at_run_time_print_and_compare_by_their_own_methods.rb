class A; def inspect = "a"; def to_s = "at"; def ==(o) = true; def hash = 1; def eql?(o) = true; end
class B < A; end
A.class_eval("def inspect = 'b'; def to_s = 'bt'; def ==(o) = false; def hash = 2; def eql?(o) = false")
p A.new, B.new, [B.new]
puts "#{A.new} #{B.new}"
p [B.new] == [B.new], [B.new].include?(1), { B.new => 1 }.key?(B.new)
class S; def initialize = @x = 1; end
class T < S; end
S.class_eval("def inspect = 'si'; def to_s = 'st'; def hash = 3; def eql?(o) = true; def ==(o) = true; def <=>(o) = 0; include Comparable")
p T.new, [T.new], T.new == T.new, [T.new] == [T.new], { T.new => 1 }[T.new], [T.new, T.new].uniq.size, [T.new, T.new].index(3)
puts "#{T.new}"
o = T.new
def o.inspect = "sing"
def o.hash = 9
p o, [o], [o].hash == [T.new].hash
module Mi; def inspect = "mi"; end
R = Class.new(S) { include Mi }
R2 = Class.new(R)
p R.new, R2.new, "#{R2.new}"
class T; prepend Mi; end
p T.new
eval "class E1; def ==(o) = true; def hash = 5; def eql?(o) = true; def inspect = 'e'; def to_s = 'es'; def <=>(o) = 0; end; class E2 < E1; end; class E3 < E2; def inspect = super + '3'; end"
p E2.new, E3.new, [E2.new] == [3], [E2.new, E2.new].uniq.size, "#{E3.new}", [E3.new].include?(4), [E2.new, E2.new].sort.size
require "date"
eval "class DD < Date; end; class DT < DateTime; end; class ER < StandardError; end; class ST < Struct.new(:a); end"
p DD.new(2020, 1, 2), DT.new(2020, 1, 2), ER.new("x"), ST.new(1)
puts DD.new(2020,1,2), ER.new("x"), ST.new(1)
p DD.new(2020,1,2) == DD.new(2020,1,2), { DD.new(2020,1,2) => 1 }[DD.new(2020,1,2)], ST.new(1) == ST.new(1), {ST.new(1) => 2}[ST.new(1)]
__END__
b
b
[b]
bt bt
false
false
false
si
[si]
true
true
1
1
0
st
sing
[sing]
false
mi
mi
"st"
mi
e
e3
true
1
"es"
true
2
#<DD: 2020-01-02 ((2458851j,0s,0n),+0s,2299161j)>
#<DT: 2020-01-02T00:00:00+00:00 ((2458851j,0s,0n),+0s,2299161j)>
#<ER: x>
#<struct ST a=1>
2020-01-02
x
#<struct ST a=1>
true
1
true
2
