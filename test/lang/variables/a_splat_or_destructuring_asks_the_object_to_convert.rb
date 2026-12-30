# A splat, a destructuring and a `&` argument convert through the object
# itself: a method defined on that one object counts, `respond_to?` can refuse,
# and `method_missing` can answer.
def show(label)
  puts "#{label}: #{yield.inspect}"
rescue Exception => e
  puts "#{label}: #{e.class}"
end

one = Object.new
def one.to_a = [1, 2]
def one.to_ary = [3, 4]
show("splat") { [*one] }
show("call splat") { [0].push(*one) }
show("masgn") { a, b = one; [a, b] }
show("masgn splat") { a, *b = one; [a, b] }
show("masgn rhs splat") { a, b = *one; [a, b] }
show("nested") { (a, b), c = one, 9; [a, b, c] }
show("block") { [one].each { |a, b| break [a, b] } }

private_to_a = Object.new
class << private_to_a
  private def to_a = [:private]
  private def to_ary = [:private_ary]
end
show("private splat") { [*private_to_a] }
show("private masgn") { a, b = private_to_a; [a, b] }

refuses = Class.new do
  def to_a = [1]
  def to_ary = [1]
  def respond_to?(name, all = false)
    $asked = [name, all]
    false
  end
end.new
show("refused splat") { [*refuses].size }
show("asked") { $asked }
show("refused masgn") { a, b = refuses; [a.equal?(refuses), b] }
show("asked") { $asked }

ghost = Class.new do
  def method_missing(name, *args)
    case name
    when :to_a then [:ghost_a, args]
    when :to_ary then [:ghost_ary, args]
    else super
    end
  end
end.new
show("missing splat") { [*ghost] }
show("missing masgn") { a, b = ghost; [a, b] }

unclaimed = Class.new do
  def method_missing(name, *) = super
end.new
show("unclaimed") { [*unclaimed].size }

claimed = Class.new do
  def respond_to_missing?(name, all) = true
  def method_missing(name, *) = super
end.new
show("claimed") { [*claimed].size }

disclaimed = Class.new do
  def respond_to_missing?(name, all) = false
  def method_missing(name, *) = [:never]
end.new
show("disclaimed") { [*disclaimed].size }

answers_nil = Object.new
def answers_nil.to_a = nil
def answers_nil.to_ary = nil
show("nil to_a") { [*answers_nil].size }
show("nil to_ary") { a, b = answers_nil; [a.equal?(answers_nil), b] }

answers_junk = Object.new
def answers_junk.to_a = 1
def answers_junk.to_ary = 1
show("junk to_a") { [*answers_junk] }
show("junk to_ary") { a, b = answers_junk; [a, b] }
show("junk block") { [answers_junk].each { |a, b| } }

raises = Object.new
def raises.to_ary = raise(IOError, "from to_ary")
show("raising to_ary") { [raises].each { |a, b| } }

class Sub < Array
  def to_ary = raise("never asked")
end
show("array subclass") { a, b = Sub[7, 8]; [a, b] }
show("array subclass block") { [Sub[7, 8]].each { |a, b| break [a, b] } }

callable = Object.new
def callable.to_proc = proc { |x| x * 10 }
show("block arg") { [1, 2].map(&callable) }

ghost_proc = Class.new do
  def method_missing(name, *) = name == :to_proc ? proc { |x| x + 1 } : super
end.new
show("missing block arg") { [1, 2].map(&ghost_proc) }
__END__
splat: [1, 2]
call splat: [0, 1, 2]
masgn: [3, 4]
masgn splat: [3, [4]]
masgn rhs splat: [1, 2]
nested: [3, 4, 9]
block: [3, 4]
private splat: [:private]
private masgn: [:private_ary, nil]
refused splat: 1
asked: [:to_a, true]
refused masgn: [true, nil]
asked: [:to_ary, true]
missing splat: [:ghost_a, []]
missing masgn: [:ghost_ary, []]
unclaimed: 1
claimed: NoMethodError
disclaimed: 1
nil to_a: 1
nil to_ary: [true, nil]
junk to_a: TypeError
junk to_ary: TypeError
junk block: TypeError
raising to_ary: IOError
array subclass: [7, 8]
array subclass block: [7, 8]
block arg: [10, 20]
missing block arg: [2, 3]
