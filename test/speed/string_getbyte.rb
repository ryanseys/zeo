# A built-in method with no operator of its own: an ordinary cached send.
def pick(i) = i.negative? ? nil : "zeo!"
n = ARGV[0].to_i
s = pick(n)
i = sum = 0
while i < n
  sum += s.getbyte(i & 3)
  i += 1
end
p sum
