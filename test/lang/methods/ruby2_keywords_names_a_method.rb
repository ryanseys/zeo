# `ruby2_keywords` with a name marks the methods the class body defines by it.
def sink(*a, **k) = [a, k]
class Relay
  def one(*a) = @target.sink(*a)
  def two(*a) = @target.sink(*a)
  def initialize(t) = @target = t
  ruby2_keywords(:one) if respond_to?(:ruby2_keywords, true)
  def stored(*a) = @stored = a
  ruby2_keywords :stored
  def replay = @target.sink(*@stored)
  define_method(:from_block) { |*a| @target.sink(*a) }
  ruby2_keywords :from_block
end
public :sink
r = Relay.new(self)
p r.one(1, k: 2), r.one(1, {k: 2}), r.two(1, k: 2)
r.stored(:a, b: 1)
p r.replay
r.stored(:a, {b: 1})
p r.replay
p r.from_block(1, k: 2)
__END__
[[1], {k: 2}]
[[1, {k: 2}], {}]
[[1, {k: 2}], {}]
[[:a], {b: 1}]
[[:a, {b: 1}], {}]
[[1], {k: 2}]
