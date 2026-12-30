# A class held by an anonymous module has a name that a later assignment replaces.
def h(s) = s && s.gsub(/0x\h+/, "0x..")
m = Module.new
m::N = Module.new
p h(m::N.name), h(m::N.inspect)
module m::K; end rescue 0
p h(m::K.name)
class m::C; end
p h(m::C.name)
m::N::Back = m
m::N::Deep = Class.new
Top = m::N
p m.name, m::N.name, Top::Deep.name, h(m::C.name)
Named = m
p m.name, m::C.name, m::N.name
t = Class.new
t.set_temporary_name("fake")
t::In = Module.new
t::In::Er = Class.new
p t.name, t, t::In, t::In::Er.name
t.set_temporary_name("other")
p t::In, t::In::Er, t.new.inspect[0,8]
t.set_temporary_name(nil)
p t.name, t::In.name, t::In::Er.name
t.set_temporary_name("#hash")
p t.name
Q = t
p t.name, t::In::Er
begin; t.set_temporary_name("x"); rescue => e; p e; end
begin; m.set_temporary_name("x"); rescue => e; p e; end
x = Module.new { module Lex; end; class Lec; end; X = 1 }
p Lex.name
a = Module.new
a::Self = a
p h(a::Self.name)
a.set_temporary_name("cyc")
p a, a::Self
p Q.name.frozen?, t.to_s.frozen?, Q.name.equal?(Q.name)
o = Module.new
o::B = Module.new
b = o.send(:remove_const, :B)
p h(b.name)
s = Struct.new(:a)
a::St = s
p h(s.name), h(s.new(1).inspect)
p h(Class.new.singleton_class.name), h(Class.new.singleton_class.inspect), String.singleton_class.name
__END__
"#<Module:0x..>::N"
"#<Module:0x..>::N"
"#<Module:0x..>::K"
"#<Module:0x..>::C"
"Top::Back"
"Top"
"Top::Deep"
"Top::Back::C"
"Top::Back"
"Top::Back::C"
"Top"
"fake"
fake
fake::In
"fake::In::Er"
other::In
other::In::Er
"#<other:"
nil
nil
nil
"#hash"
"Q"
Q::In::Er
#<RuntimeError: can't change permanent name>
#<RuntimeError: can't change permanent name>
"Lex"
"#<Module:0x..>::Self"
cyc
cyc
true
false
true
"#<Module:0x..>::B"
"cyc::St"
"#<struct cyc::St a=1>"
nil
"#<Class:#<Class:0x..>>"
nil
