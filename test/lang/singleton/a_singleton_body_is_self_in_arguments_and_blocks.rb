# Statements of a `class << obj` body whose arguments or blocks use `self`:
# it is the singleton class there too.
o = Object.new
$o = o
class << o
  p equal?(self), self.equal?($o.singleton_class)
  p [self].map { |x| x == $o.singleton_class }
  x = 3
  eval "def dd = self; p x", binding
  define_method(:me) { self }
  p(instance_methods(false).sort)
end
p o.dd.equal?(o), o.me.equal?(o)
class T
  def go(k)
    class << self
      eval "def ee = 1"
      eval "def ff = 2", binding
      puts [singleton_class?, self.inspect[0, 12]].inspect
    end
    [ee, ff]
  end
  class << self
    p equal?(T.singleton_class), self.equal?(T.singleton_class)
    eval "def gg = 3", binding
    puts self.inspect
    print self, "\n"
  end
end
t = T.new
p t.go(1), t.singleton_methods.sort, T.gg, T.instance_methods(false)
o = Object.new
p o.singleton_class.singleton_class?
class << o; p singleton_class?; p self.singleton_class?; end
class U; end
t = U.new
p t.singleton_class.singleton_class?
def t.x; class << self; p singleton_class?; end;end
t.x
__END__
true
true
[true]
3
[:dd, :me]
true
true
true
true
#<Class:T>
#<Class:T>
[true, "#<Class:#<T:"]
[1, 2]
[:ee, :ff]
3
[:go]
true
true
true
true
true
