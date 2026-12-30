top = 1
other = 2
s = "p top, other, binding.local_variables"
eval s
eval "p top"
[10].each do |i|
  inner = 3
  eval s
  eval "p [i, inner]"
  [20].each { |top| eval "p top"; p binding.local_variables; eval s }
  eval "top += 1"
end
p top
define_singleton_method(:dm) { |k| eval "p [k, top]" }
dm 4
pr = proc { |u| u }
p pr.binding.local_variables, pr.binding.local_variable_get(:top)
P = Class.new
class Q < [P].first
  body = 5
  eval "p body, binding.local_variables"
  p local_variables
end
class R; body = 6; eval "p body, binding.local_variables"; end
def meth(a) = eval("p a, binding.local_variables")
meth 7
p local_variables, binding.local_variable_defined?(:mine)
b = binding
b.local_variable_set(:fresh, 1)
p b.local_variables.size, b.eval("fresh + top")
begin
  eval "mine"
rescue NameError => e
  puts e.message
end
lambda { |q; w| w = 1; eval "p q, w" }.(8)
