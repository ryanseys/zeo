# A fiber nobody can resume again is torn down without running its `ensure`,
# and its stack is used for the next one: a program can start any number.
ran = 0
100_000.times do |i|
  f = Fiber.new do
    Fiber.yield i
  ensure
    ran += 1
  end
  raise "wrong value" unless f.resume == i
end
p ran

# The same for an enumerator left in the middle.
sum = 0
20_000.times { e = [1, 2, 3].each; sum += e.next }
p sum
__END__
0
20000
