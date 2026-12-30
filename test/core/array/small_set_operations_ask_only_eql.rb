# With sixteen elements or fewer the set operations of Array ask for `eql?`
# alone; a longer list is looked up by `hash`. An object's own answers count
# either way.

class Tag
  attr_reader :name

  def initialize(name) = @name = name

  def eql?(other)
    $asked << :eql?
    name == other.name
  end

  def hash
    $asked << :hash
    name.hash
  end

  def inspect = "Tag(#{name})"
end

def asks(label)
  $asked = []
  answer = yield
  puts "#{label}: #{answer.inspect} asked #{$asked.uniq.sort.inspect}"
end

few = [Tag.new(1), Tag.new(2), Tag.new(2)]
one = [Tag.new(2)]
asks("-") { few - one }
asks("&") { few & one }
asks("|") { few | one }
asks("difference") { few.difference(one, []) }
asks("intersection") { few.intersection(one) }
asks("union") { few.union(one, one) }
asks("intersect?") { few.intersect?(one) }

many = (1..20).map { |n| Tag.new(n) }
asks("long &") { (many & many.map { |t| Tag.new(t.name) }).size }

p [1, 1.0, 2] - [1], [1, 1.0] & [1.0], [0.0, -0.0] | [], [[1, [2]]] - [[1, [2]]]

# The one asked is the element being looked for, about each candidate.
class Asker
  def initialize(name) = @name = name

  def eql?(other)
    puts "#{inspect} asked about #{other.inspect}"
    true
  end

  def hash = 5
  def inspect = @name
end

a, b = Asker.new("a"), Asker.new("b")
p [a] - [b], [a] & [b], [a] | [b], [a].intersect?([b])
__END__
-: [Tag(1)] asked [:eql?]
&: [Tag(2)] asked [:eql?]
|: [Tag(1), Tag(2)] asked [:eql?]
difference: [Tag(1)] asked [:eql?]
intersection: [Tag(2)] asked [:eql?]
union: [Tag(1), Tag(2)] asked [:eql?]
intersect?: true asked [:eql?]
long &: 20 asked [:eql?, :hash]
[1.0, 2]
[1.0]
[0.0]
[]
a asked about b
a asked about b
b asked about a
a asked about b
[]
[a]
[a]
true
