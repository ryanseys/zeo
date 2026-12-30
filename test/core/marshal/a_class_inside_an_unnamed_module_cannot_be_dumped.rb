# A class or module that no constant path from Object reaches cannot be dumped,
# though `name` answers for one inside an unnamed module.
def t
  p yield
rescue TypeError, ArgumentError => e
  puts e.message.gsub(/0x\h+/, "0x")
end
m = Module.new
module m::N; end
class m::D; end
t { Marshal.dump(m::N) }
t { Marshal.dump(m::D) }
t { Marshal.dump(m::D.new) }
t { Marshal.dump(Module.new) }
t { Marshal.dump(Class.new.new) }
c = Class.new
c.set_temporary_name("fake_name")
t { Marshal.dump(c) }
module Keep; end
Keep::Was = m::N
t { Marshal.dump(Keep::Was) }
Named = m
t { Marshal.dump(m::D) }
__END__
can't dump anonymous module #<Module:0x>::N
can't dump anonymous class #<Module:0x>::D
can't dump anonymous class #<Module:0x>::D
can't dump anonymous module #<Module:0x>
can't dump anonymous class #<Class:0x>
undefined class/module fake_name
"\x04\bm\x0EKeep::Was"
"\x04\bc\rNamed::D"
