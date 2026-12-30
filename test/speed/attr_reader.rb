# An `attr_reader`, on a receiver whose class only the run knows.
class Point
  attr_reader :x

  def initialize(x) = @x = x
end

def pick(i) = i.negative? ? nil : Point.new(3)
n = ARGV[0].to_i
o = pick(n)
i = sum = 0
while i < n
  sum += o.x
  i += 1
end
p sum
