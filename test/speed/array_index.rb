# `Array#[]` on a receiver whose class only the run knows.
def pick(i) = i.negative? ? nil : [1, 2, 3, 4]
n = ARGV[0].to_i
a = pick(n)
i = sum = 0
while i < n
  sum += a[i & 3]
  i += 1
end
p sum
