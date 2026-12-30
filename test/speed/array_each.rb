# `Array#each` and `Array#<<`: a built-in that calls a block for each element.
n = ARGV[0].to_i
out = []
(1..n).to_a.each { |x| out << x if x.even? }
p out.size
