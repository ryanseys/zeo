# A module bound under one with no name is called after it until a constant
# path from the top gives it, and all below it, a lasting name.
m = Module.new; m::N = Module.new; m::N::Q = Class.new(StandardError)
def s(x) = x.gsub(/0x\h+/, "X")
puts s(m::N.name), s(m::N.inspect), s(m::N::Q.to_s), s(m::N::Q.new.inspect)
other = Module.new; other::Z = m::N
puts s(other::Z.name)
Z1 = m::N
p m::N, m::N::Q, m::N::Q.name.frozen?
MMN = m
p m, m::N, m::N::Q
k = Class.new { self::In = Class.new }
puts s(k::In.name)
k.set_temporary_name("fake<k>")
puts k.name, s(k::In.name)
k::In2 = Module.new
puts k::In2.name
KK = k
p KK::In, KK::In2, KK
m2 = Module.new; m2.module_eval("class Ev; class Deep; end; end; module Em; end")
puts s(m2::Ev.name), s(m2::Ev::Deep.name)
M2 = m2
p M2::Ev, M2::Ev::Deep, M2::Em
m3 = Module.new
module m3::W; class V; end; X = Class.new; end
puts s(m3::W.name), s(m3::W::V.name), s(m3::W::X.name)
class m3::Y; def self.k = name; end
puts s(m3::Y.k)
M3 = m3
p M3::W, M3::W::V, M3::W::X, M3::Y, M3::Y.k
m4 = Module.new; m4.const_set(:S, Struct.new(:a)); puts s(m4::S.new(1).inspect); m4::S.set_temporary_name(nil) rescue p $!
begin; m4::S.set_temporary_name("zz"); p m4::S; end
M4 = m4; p M4::S.new(1)
p String.name.frozen?, String.name.equal?(String.name), Class.new.name.frozen?
class Foo; end
p Foo.name.frozen?, Foo.to_s.frozen?, Foo.inspect.frozen?
m = Module.new; m::D = Data.define(:a); m::S=Struct.new(:a)
puts m::D.new(1).inspect.gsub(/0x\h+/,"X"), m::S.new(1).inspect
k = Class.new; k.set_temporary_name("fake<x>"); k::D = Data.define(:a);k::S=Struct.new(:a)
p k::D.new(1), k::S.new(1)
__END__
#<Module:X>::N
#<Module:X>::N
#<Module:X>::N::Q
#<#<Module:X>::N::Q: #<Module:X>::N::Q>
#<Module:X>::N
Z1
Z1::Q
true
MMN
Z1
Z1::Q
#<Class:X>::In
fake<k>
fake<k>::In
fake<k>::In2
KK::In
KK::In2
KK
#<Module:X>::Ev
#<Module:X>::Ev::Deep
M2::Ev
M2::Ev::Deep
M2::Em
#<Module:X>::W
#<Module:X>::W::V
#<Module:X>::W::X
#<Module:X>::Y
M3::W
M3::W::V
M3::W::X
M3::Y
"M3::Y"
#<struct a=1>
zz
#<struct M4::S a=1>
true
true
true
true
false
false
#<data a=1>
#<struct a=1>
#<data fake<x>::D a=1>
#<struct fake<x>::S a=1>
