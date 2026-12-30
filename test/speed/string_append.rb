# `<<` onto a String, and an interpolation.
n = ARGV[0].to_i
s = +""
i = 0
while i < n
  s << "#{i},"
  i += 1
end
p s.size
