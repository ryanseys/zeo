# `to_ary` is asked for wherever Ruby asks for it, and an object defining it
# answers `==` for itself.

def show(label)
  answer = begin
    yield.inspect
  rescue Exception => e
    "#{e.class}: #{e.message}"
  end
  puts "#{label}: #{answer.gsub(/0x\h+/, "0x")}"
end

class Pair
  def to_ary = [1, 2]
  def ==(other) = other.is_a?(Array)
end
show(:equal) { [1, 2] == Pair.new }
show(:compare) { [1, 2] <=> Pair.new }
show(:assoc) { [Pair.new].assoc(1).class }
show(:rassoc) { [Pair.new].rassoc(2).class }
show(:join) { [Pair.new, 3].join("-") }
show(:recursive_join) do
  a = [1]
  a << a
  a.join
ensure
  a.clear
end
show(:recursive_eql) { a = [1]; a << a; b = [1]; b << b; a.eql?(b).tap { a.clear; b.clear } }
class Claims
  def respond_to?(name, *) = true
  def ==(other) = true
end
show(:claims) { [1] == Claims.new }
show(:plain) { [1] == Object.new }
one = Object.new
def one.==(other) = true
def one.hash = 1
def one.eql?(other) = true
show(:singleton) { [[1].include?(one), [one].include?(1), [one] == [5], [one, one].uniq.size, [one].index(3)] }
__END__
equal: true
compare: 0
assoc: Array
rassoc: Array
join: "1-2-3"
recursive_join: ArgumentError: recursive array join
recursive_eql: true
claims: true
plain: false
singleton: [true, true, true, 1, 0]
