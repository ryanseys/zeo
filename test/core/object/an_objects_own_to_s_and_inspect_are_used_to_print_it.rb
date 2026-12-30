# `def obj.to_s`, and one that an `extend` brings, are nearer than the class's:
# interpolation, `puts`, `p` and a container's `inspect` all use them.
o = Object.new
def o.to_s = "own to_s"
puts "#{o}", o
print o, "\n"

o = Object.new
class << o
  def to_s = "opened"
  def inspect = "INSPECT"
end
puts "#{o}", [o].inspect, "#{{ k: o }}"
p o

defined = Object.new
defined.define_singleton_method(:to_s) { "defined" }
puts "#{defined}"

extended = Object.new.extend(Module.new { def to_s = "extended" })
puts "#{extended}"

array = [1]
def array.to_s = "array's own"
def array.inspect = "array's inspect"
puts "#{array}"
p array, [array]

string = +"str"
def string.to_s = "never asked"
puts "#{string}"

address = /0x\h+/
default = Object.new
def default.to_s = 5
puts "#{default}".sub(address, "0x")
def default.to_s = super + "!"
puts "#{default}".sub(address, "0x")
def default.inspect = super
puts default.inspect.sub(address, "0x")
__END__
own to_s
own to_s
own to_s
opened
[INSPECT]
{k: INSPECT}
INSPECT
defined
extended
array's own
array's inspect
[array's inspect]
str
#<Object:0x>
#<Object:0x>!
#<Object:0x>
