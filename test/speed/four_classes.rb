# One call site that sees four receiver classes in turn, as a visitor does.
class A; def v = 1; end
class B; def v = 2; end
class C; def v = 3; end
class D; def v = 4; end
all = [A.new, B.new, C.new, D.new]
n = ARGV[0].to_i
i = sum = 0
while i < n
  sum += all[i & 3].v
  i += 1
end
p sum
