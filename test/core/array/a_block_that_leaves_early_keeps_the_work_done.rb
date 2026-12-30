# The in-place methods write as they go, so what a `raise` or a `break`
# leaves behind is what Ruby leaves.

def show(label)
  answer = begin
    yield.inspect
  rescue Exception => e
    "#{e.class}: #{e.message}"
  end
  puts "#{label}: #{answer.gsub(/0x\h+/, "0x")}"
end

show(:map) { a = [1, 2, 3]; (a.map! { |x| raise "x" if x == 3; x * 2 } rescue 0); a }
show(:reject) { a = [1, 2, 3, 4]; (a.reject! { |x| raise "x" if x == 4; x < 3 } rescue 0); a }
show(:select) { a = [1, 2, 3, 4]; a.select! { |x| break 9 if x == 4; x > 2 }; a }
show(:sort_by) { a = [3, 1, 2]; [a.sort_by! { break 5 }, a] }
show(:cycle) { a = [1, 2]; n = 0; a.cycle { n += 1; a.clear if n == 5 }; n }
show(:reverse_each) { a = [1, 2, 3, 4]; r = []; a.reverse_each { |x| r << x; a.pop if x == 4 }; r }
show(:frozen_bare) { [1].freeze.map!.class }
show(:frozen) { [1].freeze.map! {} }
show(:delete_missing) { [1].freeze.delete(2) }
show(:delete_frozen) { [1].freeze.delete(1) }
show(:shuffle) { [1, 2, 3].shuffle(random: Class.new { def rand(n) = n }.new) }
show(:sample) { [1, 2, 3].sample(random: Class.new { def rand(n) = -1 }.new) }
show(:first_bad) { [1, 2].first("a") }
show(:drop_extra) { [1, 2].drop(1, 2) }
__END__
map: [2, 4, 3]
reject: [3, 4]
select: [3, 4]
sort_by: [5, [3, 1, 2]]
cycle: 5
reverse_each: [4, 3, 2, 1]
frozen_bare: Enumerator
frozen: FrozenError: can't modify frozen Array: [1]
delete_missing: nil
delete_frozen: FrozenError: can't modify frozen Array: [1]
shuffle: RangeError: random number too big 3
sample: RangeError: random number too small -1
first_bad: TypeError: no implicit conversion of String into Integer
drop_extra: ArgumentError: wrong number of arguments (given 2, expected 1)
