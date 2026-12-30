# A method a program defined, on a receiver whose class only the run knows.
class Adder
  def add(a, b) = a + b
end

def pick(i) = i.negative? ? nil : Adder.new
n = ARGV[0].to_i
o = pick(n)
i = sum = 0
while i < n
  sum = o.add(sum, i)
  i += 1
end
p sum
