# With `inherit` false, a singleton class answers for the methods of the one
# object it belongs to.
def flags(singleton, *names)
  names.to_h do |n|
    [n, [singleton.method_defined?(n, false), singleton.public_method_defined?(n, false), singleton.private_method_defined?(n, false)]]
  end
end

p $LOAD_PATH.singleton_class.method_defined?(:resolve_feature_path, false)

one = Object.new
def one.x = 1
class << one
  private def y = 1
end
p flags(one.singleton_class, :x, :y, :to_s)
p one.singleton_class.method_defined?(:to_s)

class Parent
  def self.a = 1
  class << self
    attr_accessor :c
    private def b = 1
  end
end

class Child < Parent
end

p flags(Parent.singleton_class, :a, :b, :c, :new)
p flags(Child.singleton_class, :a, :b, :c, :new)
__END__
true
{x: [true, true, false], y: [false, false, true], to_s: [false, false, false]}
true
{a: [true, true, false], b: [false, false, true], c: [true, true, false], new: [false, false, false]}
{a: [false, false, false], b: [false, false, false], c: [false, false, false], new: [false, false, false]}
