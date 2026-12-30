# An arity error names the required keywords the call left out.
def report
  p yield
rescue ArgumentError => e
  puts e.message
end

def one(a:) = a
def two(x, a:, b:, c: 1) = [x, a, b, c]
def optional(a: 1) = a

report { one(1) }
report { one({a: 1}) }
report { two }
report { two(1, 2) }
report { two(1, 2, a: 1, b: 2) }
report { two(1, 2, a: 1) }
report { optional(1) }
report { send(:one, 1) }
report { method(:two).call(1, 2, 3) }
report { ->(a:) { a }.call(1) }
report { ->(x, a:, b:) { a }.call }
report { ->(x, y = 1, a:) { a }.call }
report { ->(x, *y, a:) { a }.call }
report { ->(x, a: 1) { a }.call }

class C
  define_method(:d) { |a:| a }
  def initialize(k:) = nil
end
report { C.new.d(1) }
report { C.new(1) }
__END__
wrong number of arguments (given 1, expected 0; required keyword: a)
wrong number of arguments (given 1, expected 0; required keyword: a)
wrong number of arguments (given 0, expected 1; required keywords: a, b)
wrong number of arguments (given 2, expected 1; required keywords: a, b)
wrong number of arguments (given 2, expected 1; required keywords: a, b)
wrong number of arguments (given 2, expected 1; required keywords: a, b)
wrong number of arguments (given 1, expected 0)
wrong number of arguments (given 1, expected 0; required keyword: a)
wrong number of arguments (given 3, expected 1; required keywords: a, b)
wrong number of arguments (given 1, expected 0; required keyword: a)
wrong number of arguments (given 0, expected 1; required keywords: a, b)
wrong number of arguments (given 0, expected 1..2; required keyword: a)
wrong number of arguments (given 0, expected 1+; required keyword: a)
wrong number of arguments (given 0, expected 1)
missing keyword: :k
wrong number of arguments (given 1, expected 0; required keyword: k)
