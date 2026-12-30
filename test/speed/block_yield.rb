# `yield` to a block that updates a local outside it.
def each_upto(n)
  i = 0
  while i < n
    yield i
    i += 1
  end
end

sum = 0
each_upto(ARGV[0].to_i) { |i| sum += i }
p sum
