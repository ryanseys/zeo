# What a pattern asks of an object: its own `deconstruct`, once for a `case`,
# and a class's own `===`.
p((case 10**30; in Integer then 1 end))
class MA < Array; end
class MH < Hash; end
class MS < String; end
p((case MA[1,2]; in Array then 1 end))
p((case MA[1,2]; in [1,2] then 1 end))
p((case MA[1,2]; in MA then 1 end))
p((case MH[a: 1]; in {a: 1} then 1 end))
p((case MH[a: 1]; in Hash then 1 end))
p((case MS.new("a"); in String then 1 end))
class Odd; def self.===(o) = o.is_a?(Integer) && o.odd?; end
p((case 3; in Odd then 1 end))
p((case 4; in Odd then 1 else 2 end))
o = Object.new
def o.deconstruct = (puts "dec"; [0, 1])
p((case o; in [1, 2] then 1; in [*, 3, *] then 2; in ([0, 2] | [0, 1]) => x then 3 end))
p((case o; in [1] then 1 else :else end))
def o.deconstruct_keys(k) = (p k; {a: 1, b: 2})
p((case o; in {b: 1} then 1; in {a: 1, b:} then b end))
p((case o; in {a: 1, **r} then r end))
a = [1, 2]
def a.deconstruct = [3, 4]
p((case a; in [3, 4] then 1 else 2 end))
h = {a: 1}
def h.deconstruct_keys(k) = {z: 1}
p((case h; in {z: 1} then 1 else 2 end))
q = Object.new
def q.respond_to?(*a) = (p a; false)
p((case q; in Object[] then 1 else 2 end), (case q; in {a: 1} then 1 else 2 end))
q = Object.new
def q.deconstruct = ""
def q.deconstruct_keys(k) = nil
begin; case q; in Object[] then 1 else 2 end; rescue TypeError => e; p e.message; end
begin; case q; in {a: 1} then 1 else 2 end; rescue TypeError => e; p e.message; end
q = Object.new
def q.deconstruct = MA[0, 1]
p((case q; in [0, *r] then r end))
class PV; private def deconstruct = [1]; end
p((case PV.new; in [1] then 1 else 2 end))
class RM; def respond_to_missing?(n, p) = n == :deconstruct; def method_missing(n, *a) = [7]; end
p((case RM.new; in [7] then 1 else 2 end))
n = 0
case [5, o]; in [5, [0, 2]] then 1; in [5, [0, 1]] then p :nested end
2.times { |i| o2 = [i, i]; case o2; in [0, *] then p :zero; in [1, *] then p :one end }
case o
in [5, _] then 1
in [0, z] if z > 5 then 2
in [0, z] unless z > 5 then p z
end
begin; o => [5, 6]; rescue NoMatchingPatternError => e; puts e.message.gsub(/0x\h+/, ""); end
p((o in [0, 1]))
__END__
1
1
1
1
1
1
1
1
2
dec
3
dec
:else
[:b]
[:a, :b]
2
nil
{b: 2}
1
1
[:deconstruct]
[:deconstruct_keys]
2
2
"deconstruct must return Array"
"deconstruct_keys must return Hash"
[1]
2
1
dec
dec
:nested
:zero
:one
dec
1
dec
#<Object:>: 5 === 0 does not return true
dec
true
