# `using` in a block activates until that block ends when `self` is the module
# the block builds, and until the file ends when it is `main`.
module Shout
  refine String do
    def shout = upcase + "!"
    def size = "refined"
  end
  refine Array do
    def each_twice; each { |x| yield x; yield x }; end
  end
end
K4 = Class.new do
  using Shout
  def a = "abc".size
  def b = ["x"].each_twice { |x| p x.shout }
  p respond_to?(:zork), "a".send(:shout), "a".respond_to?(:shout)
  p %w[a b].map(&:shout)
  p "q"&.shout
  p "lit".size
end
p K4.new.a
K4.new.b
p "abc".size
class Late < Class.new
  using Shout
  p "x".shout
end
p ("x".shout rescue "none")

p Module.new {
  r = Module.new { refine(Integer) { def dbl = self * 2 } }
  using r
  p 4.dbl
}.name
p((4.dbl rescue "none"))
begin
  using 3
rescue TypeError => e
  puts e.message
end
[1].each { using Module.new { refine(Integer) { def dbl = self * 20 } } }
p 4.dbl
def activate = using(Shout)
begin
  activate
rescue RuntimeError => e
  puts e.message
end
__END__
false
"A!"
true
["A!", "B!"]
"Q!"
"refined"
"refined"
"X!"
"X!"
3
"X!"
"none"
8
nil
"none"
wrong argument type Integer (expected Module)
80
main.using is permitted only at toplevel
