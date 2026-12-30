# A call site that has answered for a class once takes a shorter way through
# the runtime. Each part runs a site often enough to be on it, then asks for
# what only the long way used to be asked: a raise, a backtrace, a block, a
# redefinition, a frozen receiver, the end of the stack.

# A raise from a built-in, and the frame it names.
def fetch(a, i) = a.fetch(i)
list = [10, 20]
3.times { |i| fetch(list, i % 2) }
2.times do
  fetch(list, 9)
rescue IndexError => e
  puts e.message, e.backtrace_locations.first(2).map { |l| "#{l.lineno} #{l.label}" }
end
puts fetch(list, 1)

# A block handed to a cached call, broken out of and returned from.
def first_over(a, n) = a.each { |x| return x if x > n }
def index_over(a, n) = a.each_with_index { |x, i| break i if x > n }
4.times { |n| p [first_over([1, 2, 3, 4], n), index_over([1, 2, 3, 4], n)] }

# Where a block called by a built-in says it was called from.
def where(a) = a.map { caller(1, 2).map { |c| c[/\d+:in .*/] } }
3.times { where([1]) }
p where([1])

# A `hash` that raises while the built-in looks a key up.
class Key
  attr_accessor :bad

  def hash = bad ? raise("no hash today") : 7
  def eql?(other) = true
end
def look(h, k) = h.key?(k)
key = Key.new
table = { key => 1 }
3.times { look(table, key) }
p look(table, key)
key.bad = true
2.times do
  look(table, key)
rescue => e
  puts e.message
end
key.bad = false
p look(table, key)

# A method redefined, and again, after its site has answered.
def width(s) = s.length
3.times { width("abc") }
class String
  alias_method :old_length, :length
  def length = old_length * 100
end
p width("abc")
class String
  def length = old_length
end
p width("abc")

# One object answering for itself.
def name_of(o) = o.name
Named = Struct.new(:name)
one, two = Named.new("one"), Named.new("two")
3.times { name_of(one) }
def two.name = "only two"
p name_of(one), name_of(two)

# A writer whose receiver freezes, and one whose value is the answer.
class Box
  attr_writer :v
  attr_reader :v
end
def put(b, v) = b.v = v
def get(b) = b.v
box = Box.new
3.times { |i| put(box, "v#{i}") }
p put(box, [1]), get(box)
box.freeze
begin
  put(box, 2)
rescue FrozenError => e
  puts e.message.sub(/0x\h+/, "0x")
end
p get(box)
begin
  box.send(:v, 1)
rescue ArgumentError => e
  puts e.message
end

# The wrong number of arguments, at a site that was right before.
def join(a, *rest) = a.join(*rest)
3.times { join([1, 2], "-") }
begin
  join([1, 2], "-", "+")
rescue ArgumentError => e
  puts e.message
end

# The end of the stack, reached through a cached call both ways.
def down(a) = a.each { |x| down(x) }
loop_list = []
loop_list << loop_list
begin
  down(loop_list)
rescue SystemStackError => e
  puts e.message
end
loop_list.clear
class Deep
  def go(n) = other.go(n + 1)
  def other = self
end
begin
  Deep.new.go(0)
rescue SystemStackError => e
  puts e.message
end
p fetch(list, 0)
__END__
index 9 outside of array bounds: -2...2
7 Array#fetch
7 Object#fetch
index 9 outside of array bounds: -2...2
7 Array#fetch
7 Object#fetch
20
[1, 0]
[2, 1]
[3, 2]
[4, 3]
[["23:in 'Array#map'", "23:in 'Object#where'"]]
true
no hash today
no hash today
true
300
3
"one"
"only two"
[1]
[1]
can't modify frozen Box: #<Box:0x @v=[1]>
[1]
wrong number of arguments (given 1, expected 0)
wrong number of arguments (given 2, expected 0..1)
stack level too deep
stack level too deep
10
