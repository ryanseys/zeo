# `include`, `prepend` and `extend` check every argument before they add
# one, and the methods under them do not exist on a class or a refinement.
def t(l); r = yield; puts "#{l}: #{r.inspect}"; rescue Exception => e; puts "#{l}: #{e.class}: #{e.message}"; end
module R; refine(String) { def x = 1 }; end
module M; end
module N; include M; end
K = Class.new
ref = R.refinements[0]
class << K; def inspect = "K"; end
t(1) { K.include }
t(2) { K.prepend }
t(3) { K.extend }
t(4) { K.include(String) }
t(5) { K.include(3) }
t(6) { K.include(ref) }
t(7) { K.prepend(ref) }
t(8) { Object.new.extend(ref) }
t(9) { M.include(M) }
t(10) { M.include(N) }
t(11) { M.prepend(N) }
t(12) { M.prepend(M) }
t(13) { K.include(M, 3); K.ancestors.include?(M) }
t(14) { K.ancestors.include?(M) }
t(15) { ref.include(M) }
t(16) { ref.prepend(M) }
t(17) { ref.include }
t(18) { K.new.extend(3) }
t(19) { K.new.extend(String) }
%i[append_features prepend_features extend_object refine module_function].each do |name|
  t(name) { K.send(name, M) }
  t(name) { Class.private_method_defined?(name) }
  t(name) { Module.private_method_defined?(name) }
  t(name) { Class.private_instance_methods.include?(name) }
  t(name) { K.respond_to?(name, true) }
  t(name) { ref.send(name, K) }
end
t(20) { Class.undefined_instance_methods.sort }
t(21) { Refinement.undefined_instance_methods.sort }
t(22) { R.module_eval { refine(String, &:x) } }
t(23) { R.module_eval { refine(String, &proc { }) } }
t(24) { R.module_eval { refine(3) { } } }
t(25) { R.module_eval { refine(String) } }
t(26) { ref.send(:import_methods) }
t(27) { ref.send(:import_methods, Kernel) rescue $!.message[0..60] }
t(28) { ref.send(:import_methods, String) }
t(29) { ref.send(:import_methods, 3) }
t(30) { ref.target }
t(31) { M.send(:append_features, 3) }
t(32) { M.send(:extend_object, 3) }
t(33) { M.freeze; M.include(Comparable) }
t(34) { K.freeze; K.include(Comparable) }
t(35) { M.send(:module_function, 3) }
t(36) { Module.new { extend self; def q = 1 }.q }
t(37) { Module.new { refine(String) { def in_new = "new" } }.refinements.size }
t(38) { Enumerator::Chain.undefined_instance_methods.sort }
t(39) { [1].each.+([2]).next }
t(40) { Enumerator.product([1]).peek }
t(41) { Thread::Queue.new.dup }
t(42) { Thread::ConditionVariable.new.clone }
__END__
1: ArgumentError: wrong number of arguments (given 0, expected 1+)
2: ArgumentError: wrong number of arguments (given 0, expected 1+)
3: ArgumentError: wrong number of arguments (given 0, expected 1+)
4: TypeError: wrong argument type Class (expected Module)
5: TypeError: wrong argument type Integer (expected Module)
6: TypeError: Cannot include refinement
7: TypeError: Cannot prepend refinement
8: TypeError: Cannot extend object with refinement
9: ArgumentError: cyclic include detected
10: ArgumentError: cyclic include detected
11: ArgumentError: cyclic prepend detected
12: ArgumentError: cyclic prepend detected
13: TypeError: wrong argument type Integer (expected Module)
14: false
15: TypeError: Refinement#include has been removed
16: TypeError: Refinement#prepend has been removed
17: TypeError: Refinement#include has been removed
18: TypeError: wrong argument type Integer (expected Module)
19: TypeError: wrong argument type Class (expected Module)
append_features: NoMethodError: undefined method 'append_features' for class K
append_features: false
append_features: true
append_features: false
append_features: false
append_features: NoMethodError: undefined method 'append_features' for module #<refinement:String@R>
prepend_features: NoMethodError: undefined method 'prepend_features' for class K
prepend_features: false
prepend_features: true
prepend_features: false
prepend_features: false
prepend_features: NoMethodError: undefined method 'prepend_features' for module #<refinement:String@R>
extend_object: NoMethodError: undefined method 'extend_object' for class K
extend_object: false
extend_object: true
extend_object: false
extend_object: false
extend_object: NoMethodError: undefined method 'extend_object' for module #<refinement:String@R>
refine: NoMethodError: undefined method 'refine' for class K
refine: false
refine: true
refine: false
refine: false
refine: ArgumentError: no block given
module_function: NoMethodError: undefined method 'module_function' for class K
module_function: false
module_function: true
module_function: false
module_function: false
module_function: TypeError: K is not a symbol nor a string
20: [:append_features, :extend_object, :module_function, :prepend_features, :refine]
21: [:append_features, :extend_object, :prepend_features]
22: ArgumentError: can't pass a Proc as a block to Module#refine
23: ArgumentError: can't pass a Proc as a block to Module#refine
24: TypeError: wrong argument type Integer (expected Class or Module)
25: ArgumentError: no block given
26: ArgumentError: wrong number of arguments (given 0, expected 1+)
27: "Can't import method which is not defined with Ruby code: Kern"
28: TypeError: wrong argument type Class (expected Module)
29: TypeError: wrong argument type Integer (expected Module)
30: String
31: TypeError: wrong argument type Integer (expected Class)
32: TypeError: can't define singleton
33: FrozenError: can't modify frozen Module: M
34: FrozenError: can't modify frozen Class: K
35: FrozenError: can't modify frozen Module: M
36: 1
37: 1
38: [:feed, :next, :next_values, :peek, :peek_values]
39: NoMethodError: undefined method 'next' for an instance of Enumerator::Chain
40: NoMethodError: undefined method 'peek' for an instance of Enumerator::Product
41: NoMethodError: undefined method 'initialize_copy' for an instance of Thread::Queue
42: NoMethodError: undefined method 'initialize_copy' for an instance of Thread::ConditionVariable
