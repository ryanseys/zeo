# Every blockless iteration method answers an Enumerator that knows its size.

def show(label)
  answer = begin
    yield.inspect
  rescue Exception => e
    "#{e.class}: #{e.message}"
  end
  puts "#{label}: #{answer.gsub(/0x\h+/, "0x")}"
end

%i[each map select delete_if sort_by! each_index reverse_each permutation cycle
   min_by filter_map each_entry chunk keep_if].each do |name|
  show(name) { [1, 2, 3].send(name).size }
end
[0, 1, 2, 4, -1].each do |k|
  %i[combination permutation repeated_combination repeated_permutation].each do |name|
    show([name, k]) { [[1, 2, 3].send(name, k).size, [1, 2, 3].send(name, k).to_a.size] }
  end
end
show(:cycle_three) { [1].cycle(3).size }
show(:cycle_empty) { [].cycle.size }
show(:cycle_bad) { [1].cycle("a").size }
show(:slices) { (1..10).each_slice(3).size }
show(:endless_slices) { (1..).each_slice(3).size }
show(:conses) { (1..10).each_cons(3).size }
show(:reverse) { (1..3).reverse_each.size }
show(:reverse_endless) { (1..).reverse_each.size }
show(:reverse_beginless) { (..3).reverse_each.size }
sized = Object.new.extend(Enumerable)
def sized.each = yield(1)
def sized.size = 42
show(:own_size) { [sized.map.size, sized.each_slice(5).size, sized.cycle(2).size, sized.to_enum.size] }
show(:struct) { s = Struct.new(:a, :b).new(1, 2); [s.each.size, s.each_pair.size, s.select.size] }
show(:upto) { [1.upto(5).size, 5.downto(1.5).size, (2**100).downto(2**100 - 2).size] }
show(:step) { 1.step(10, 3).size }
__END__
each: 3
map: 3
select: 3
delete_if: 3
sort_by!: 3
each_index: 3
reverse_each: 3
permutation: 6
cycle: Infinity
min_by: 3
filter_map: 3
each_entry: 3
chunk: 3
keep_if: 3
[:combination, 0]: [1, 1]
[:permutation, 0]: [1, 1]
[:repeated_combination, 0]: [1, 1]
[:repeated_permutation, 0]: [1, 1]
[:combination, 1]: [3, 3]
[:permutation, 1]: [3, 3]
[:repeated_combination, 1]: [3, 3]
[:repeated_permutation, 1]: [3, 3]
[:combination, 2]: [3, 3]
[:permutation, 2]: [6, 6]
[:repeated_combination, 2]: [6, 6]
[:repeated_permutation, 2]: [9, 9]
[:combination, 4]: [0, 0]
[:permutation, 4]: [0, 0]
[:repeated_combination, 4]: [15, 15]
[:repeated_permutation, 4]: [81, 81]
[:combination, -1]: [0, 0]
[:permutation, -1]: [0, 0]
[:repeated_combination, -1]: [0, 0]
[:repeated_permutation, -1]: [0, 0]
cycle_three: 3
cycle_empty: 0
cycle_bad: TypeError: no implicit conversion of String into Integer
slices: 4
endless_slices: Infinity
conses: 8
reverse: 3
reverse_endless: TypeError: can't iterate from NilClass
reverse_beginless: Infinity
own_size: [42, 9, 84, nil]
struct: [2, 2, 2]
upto: [5, 4, 3]
step: 4
