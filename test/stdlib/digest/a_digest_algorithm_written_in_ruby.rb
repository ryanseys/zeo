# A digest algorithm written in Ruby supplies `reset`, `update` and `finish`;
# `Digest::Instance` and `Digest::Class` do the rest.
require "digest"
class Sum < Digest::Class
  def initialize; @s = 0; end
  def reset; @s = 0; self; end
  def update(x); x.each_byte{|b| @s += b}; self; end
  alias << update
  def finish; [@s].pack("N"); end
  private :finish
end
def t; yield; rescue Exception => e; [e.class, e.message]; end
s = Sum.new
s << "abc"
p s, s.to_s, s.hexdigest, s.digest, s.length, s.size, s.digest_length, t{s.block_length}
p s == "00000126", s == Sum.new, s == 3, s == s.dup
p s.hexdigest("a"), s.digest("a"), s.to_s, s.digest!, s.to_s
s << "abc"; p s.hexdigest!, s.to_s, s.new.class, s.base64digest
p Sum.hexdigest("abc"), Sum.digest("abc"), Sum.base64digest("abc")
class Blank < Digest::Class; end
b = Blank.new
p t{b.update("a")}, t{b << "a"}, t{b.reset}, t{b.digest}, t{Blank.digest}, t{Blank.digest("a")}, t{b.block_length}, t{Blank.new(1)}
# With data, a digest hashes that data alone and is left empty.
m = Digest::MD5.new << "x"
p m.hexdigest("abc") == Digest::MD5.hexdigest("abc"), m == Digest::MD5.new
p Digest::Instance.instance_methods(false).sort, Digest::Instance.private_instance_methods(false).sort
p Digest::Class.singleton_methods(false).sort, Digest::Class.instance_methods(false)
__END__
#<Sum: 00000126>
"00000126"
"00000126"
"\x00\x00\x01&"
4
4
4
[RuntimeError, "Sum does not implement block_length()"]
true
false
false
true
"00000061"
"\x00\x00\x00a"
"00000000"
"\x00\x00\x00\x00"
"00000000"
"00000126"
"00000000"
Sum
"AAAAAA=="
"00000126"
"\x00\x00\x01&"
"AAABJg=="
[RuntimeError, "Blank does not implement update()"]
[RuntimeError, "Blank does not implement update()"]
[RuntimeError, "Blank does not implement reset()"]
[RuntimeError, "Blank does not implement finish()"]
[ArgumentError, "no data given"]
[RuntimeError, "Blank does not implement reset()"]
[RuntimeError, "Blank does not implement block_length()"]
[ArgumentError, "wrong number of arguments (given 1, expected 0)"]
true
true
[:<<, :==, :base64digest, :base64digest!, :block_length, :digest, :digest!, :digest_length, :file, :hexdigest, :hexdigest!, :inspect, :length, :new, :reset, :size, :to_s, :update]
[:finish]
[:base64digest, :digest, :file, :hexdigest]
[]
