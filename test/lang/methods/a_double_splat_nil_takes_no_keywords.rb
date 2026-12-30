# `**nil` says a callable takes no keywords: `parameters` lists it, and
# keywords given to it are refused before its arity is looked at.
def report
  p yield
rescue ArgumentError => e
  puts "#{e.class}: #{e.message}"
end

def m(**nil) = :m
def with_args(a, b = 1, *r, **nil, &blk) = [a, b, r]

p method(:m).parameters
p method(:with_args).parameters
p method(:with_args).arity
p lambda { |**nil| }.parameters
p proc { |a, **nil| }.parameters
p proc { |a, **nil| }.arity

report { m(k: 1) }
report { m({k: 1}) }
report { with_args(1, k: 1) }
report { with_args({k: 1}) }
report { ->(**nil) { :l }.call(k: 1) }
report { ->(a, **nil) { a }.call(k: 1) }
report { ->(a, **nil) { a }.call({k: 1}) }
report { ->(a, **nil) { a }.call }
report { proc { |a, **nil| a }.call(k: 1) }
report { proc { |a, **nil| a }.call({k: 1}) }

# The unbound method, a method defined from a block, and an override check.
class C
  define_method(:d) { |**nil| :d }
  def initialize(**nil) = nil
end
p C.instance_method(:d).parameters
report { C.new.d(k: 1) }
report { C.new(k: 1) }
report { C.new.d(**{}) }
__END__
[[:nokey]]
[[:req, :a], [:opt, :b], [:rest, :r], [:nokey], [:block, :blk]]
-2
[[:nokey]]
[[:opt, :a], [:nokey]]
1
ArgumentError: no keywords accepted
ArgumentError: wrong number of arguments (given 1, expected 0)
ArgumentError: no keywords accepted
[{k: 1}, 1, []]
ArgumentError: no keywords accepted
ArgumentError: no keywords accepted
{k: 1}
ArgumentError: wrong number of arguments (given 0, expected 1)
ArgumentError: no keywords accepted
{k: 1}
[[:nokey]]
ArgumentError: no keywords accepted
ArgumentError: no keywords accepted
:d
