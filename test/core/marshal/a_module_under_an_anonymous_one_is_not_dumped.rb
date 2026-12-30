# A module named only through an anonymous one is anonymous to a dump.

m = Module.new
m::N = Module.new
begin; Marshal.dump(m::N); rescue => e; p e.class; puts e.message.sub(/0x\h+/, ""); end
__END__
TypeError
can't dump anonymous module #<Module:>::N
