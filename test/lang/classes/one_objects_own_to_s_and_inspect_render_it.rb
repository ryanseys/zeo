# A `to_s` or `inspect` that only one object has is asked for wherever ruby
# renders the object.
require 'stringio'
o = Object.new
def o.to_s = "own to_s"
def o.inspect = "own inspect"
puts o
puts [o, [o]]
print o, "\n"
$stdout << o << "\n"
$stdout.write(o, "\n")
p o
p [o], {o => o}
puts [o].inspect, [o].to_s
puts [o, 1].join("-")
puts String(o), "%s %p" % [o, o], format("%-10s|", o)
puts "a" + o.to_s
io = StringIO.new
io.puts o
io.print o
io << o
io.write o
p io.string
pp o
begin
  raise "x #{o}"
rescue => e
  p e
end
S = Struct.new(:a)
p S.new(o)
class Holder; def initialize(v) = @v = v; end
puts Holder.new(o).inspect.sub(/0x\h+/, "")
s = :sym.to_proc
def s.to_s = "proc"
puts s
a = [1]
def a.to_s = "array"
def a.inspect = "own array"
puts "#{a}"
puts a
p a, [a]
h = {a: 1}
def h.to_s = "hash"
def h.inspect = "own hash"
puts h, "#{h}"
p h, [h]
c = Class.new
def c.to_s = "a class"
def c.inspect = "own class"
puts c, "#{c}"
p c, [c]
m = Module.new
def m.name = "N"
puts m.to_s.sub(/0x\h+/, "")
bad = Object.new
def bad.to_s = 5
puts bad.then { |b| "#{b}".sub(/0x\h+/, "") }
$stdout.puts "%s" % c
puts [nil, c].join(",")
r = (1..2)
puts r
str = +"s"
def str.to_s = "never"
def str.inspect = "own str"
puts str, "#{str}"
p str, [str]

# The default a `super` reaches, a method defined at run time, and an extend.
class A; def initialize = @x = 1; end
a = A.new
def a.to_s = "<" + super.sub(/0x\h+/, "") + ">"
def a.inspect = "[" + super.sub(/0x\h+/, "") + "]"
puts a; p a; puts "#{a}"
A.define_method(:to_s) { "defined" }
A.define_method(:inspect) { "definsp" }
b = A.new
puts b, "#{b}", [b].inspect
p b
module Loud; def to_s = "loud"; def inspect = "LOUD"; end
c = Object.new.extend(Loud)
puts c, "#{c}"; p c, [c]
d = [1,2].extend(Loud)
puts "#{d}"; p d, [d]
module Quiet; def inspect = "<#{super}>"; end
e = [1,2].extend(Quiet)
p e, [e]
f = "s".dup.extend(Quiet)
p f, [f]
class Sub < Array; end
s = Sub.new([1])
def s.inspect = "sub" + super
p s, [s]
__END__
own to_s
own to_s
own to_s
own to_s
own to_s
own to_s
own inspect
[own inspect]
{own inspect => own inspect}
[own inspect]
[own inspect]
own to_s-1
own to_s
own to_s own inspect
own to_s  |
aown to_s
"own to_s\nown to_sown to_sown to_s"
own inspect
#<RuntimeError: x own to_s>
#<struct S a=own inspect>
#<Holder: @v=own inspect>
proc
array
1
own array
[own array]
hash
hash
own hash
[own hash]
a class
a class
own class
[own class]
#<Module:>
#<Object:>
a class
,a class
1..2
s
s
own str
[own str]
<#<A:>>
[#<A: @x=1>]
<#<A:>>
defined
defined
[definsp]
definsp
loud
loud
LOUD
[LOUD]
loud
LOUD
[LOUD]
<[1, 2]>
[<[1, 2]>]
<"s">
[<"s">]
sub[1]
[sub[1]]
