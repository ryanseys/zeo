# Sizes too large to hold, and Range arguments that are subclasses or reach
# outside the Array.

def show(label)
  answer = begin
    yield.inspect
  rescue Exception => e
    "#{e.class}: #{e.message}"
  end
  puts "#{label}: #{answer.gsub(/0x\h+/, "0x")}"
end

show(:new_huge) { Array.new(2**62) }
show(:new_negative) { Array.new(-1) }
show(:new_break) { Array.new(3) { |i| break i if i == 2; i } }
show(:new_word) { Array.new("a") }
show(:initialize_partly) { a = [1, 2, 3]; (a.send(:initialize, 5) { |i| raise "x" if i == 2; i } rescue 1); a }
show(:times_huge) { [1, 2] * (2**62) }
show(:times_negative) { [1, 2] * -1 }
show(:product_huge) { ([0] * 1000).product([0] * 1000, [0] * 1000, [0] * 1000, [0] * 10**7) }
show(:product_break) { n = 0; ([0] * 1000).product([0] * 1000, [0] * 1000, [0] * 1000) { n += 1; break n if n > 3 } }
class Span < Range; end
show(:subclass) { a = [1, 2, 3, 4, 5]; [a[Span.new(1, 2)], a.values_at(Span.new(1, 7)), a.slice!(Span.new(1, 2)), a, a.fill(0, Span.new(0, 1))] }
show(:store_endless) { a = [1, 2, 3]; a[1..] = 9; a }
show(:store_outside) { a = [1, 2, 3]; a[-5..1] = 9; a }
show(:values_outside) { [1, 2].values_at(-5..1) }
show(:fill_outside) { [1, 2].fill(0, -5..1) }
show(:fill_huge) { [1, 2].fill(0, 1, 2**62) }
show(:insert_huge) { [1].insert(2**61, 1) }
__END__
new_huge: ArgumentError: array size too big
new_negative: ArgumentError: negative array size
new_break: 2
new_word: TypeError: no implicit conversion of String into Integer
initialize_partly: [0, 1]
times_huge: ArgumentError: argument too big
times_negative: ArgumentError: negative argument
product_huge: RangeError: too big to product
product_break: 4
subclass: [[2, 3], [2, 3, 4, 5, nil, nil, nil], [2, 3], [0, 0, 5], [0, 0, 5]]
store_endless: [1, 9]
store_outside: RangeError: -5..1 out of range
values_outside: RangeError: -5..1 out of range
fill_outside: RangeError: -5..1 out of range
fill_huge: ArgumentError: argument too big
insert_huge: IndexError: index 2305843009213693952 too big
