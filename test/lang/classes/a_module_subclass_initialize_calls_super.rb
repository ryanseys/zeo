# `super` in `initialize` of a `class X < Module` reaches the parent's
# `initialize`, then Module's own, which runs a block in the new module.
class Tagged < Module
  def initialize(tag)
    @tag = tag
    super()
    define_method(:tag) { tag }
  end
  attr_reader :tag
end
one = Tagged.new(3)
p one.class, one.tag, defined?(one.tag)
class UsesOne; include Tagged.new(4); end
p UsesOne.new.tag

class Counted < Tagged
  def initialize(tag, count)
    super(tag) { }
    @count = count
  end

  def included(base)
    super
    p [:included, base, @tag, @count]
  end
end
class UsesTwo; include Counted.new(:t, 5); end
p UsesTwo.new.tag

class WithBody < Module
  def initialize(&body)
    p defined?(super)
    super(&body)
  end
end
class UsesThree; include WithBody.new { def body = 9 }; end
p UsesThree.new.body

class TooMany < Module
  def initialize(x) = super
end
begin
  TooMany.new(1)
rescue ArgumentError => e
  puts e.message
end
__END__
Tagged
3
"method"
4
[:included, UsesTwo, :t, 5]
:t
"super"
9
wrong number of arguments (given 1, expected 0)
