# A Struct member, read and written.
Pair = Struct.new(:a, :b)
n = ARGV[0].to_i
o = Pair.new(1, 2)
i = 0
while i < n
  o.a = o.b + i
  i += 1
end
p o.a
