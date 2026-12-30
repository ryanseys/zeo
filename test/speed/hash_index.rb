# `Hash#[]` with a Symbol key, on a receiver whose class only the run knows.
def pick(i) = i.negative? ? nil : { a: 1, b: 2, c: 3 }
n = ARGV[0].to_i
h = pick(n)
i = sum = 0
while i < n
  sum += h[:b]
  i += 1
end
p sum
