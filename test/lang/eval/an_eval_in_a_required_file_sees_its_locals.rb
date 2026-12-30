# A required file has local variables of its own: `eval` and `binding` there
# see them, under the names the file wrote, and not the main program's.
mine = :main
require_relative "an_eval_in_a_required_file_sees_its_locals/required"
require_relative "an_eval_in_a_required_file_sees_its_locals/no_locals"
p local_variables, binding.local_variables
eval "p mine"
class S < [P].first; x = 1; eval "p x"; p binding.local_variables; end
[1].each { |z| p binding.local_variables }
__END__
1
2
[:top, :other, :s, :pr, :b, :e]
1
1
2
[:i, :inner, :top, :other, :s, :pr, :b, :e]
[10, 3]
20
[:top, :i, :inner, :other, :s, :pr, :b, :e]
20
2
[:top, :i, :inner, :other, :s, :pr, :b, :e]
2
[4, 2]
[:top, :other, :s, :pr, :b, :e]
2
5
[:body]
[:body]
6
[:body]
7
[:a]
[:top, :other, :s, :pr, :b, :e]
false
7
3
undefined local variable or method 'mine' for main
8
1
[]
nil
[:mine]
[:mine]
:main
1
[:x]
[:z, :mine]
