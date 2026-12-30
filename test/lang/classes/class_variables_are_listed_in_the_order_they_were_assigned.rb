# `class_variables` answers in assignment order, and the singleton class of a class
# looks up the variables of that class and its ancestors.
class A; @@a = 1; class << self; @@b = 2; def b = @@b; end; end
p A.class_variables, A.b
class E; @@z=1;@@y=1;@@x=1;@@w=1; end
p E.class_variables
E.remove_class_variable(:@@y); p E.class_variables
class C; @@a = 1; end
class S < C; @@s = 2; end
k = S.singleton_class
p k.class_variables, k.class_variables(false), k.class_variable_defined?(:@@a), k.class_variable_get(:@@s), k.class_variable_get(:@@a)
k.class_variable_set(:@@a, 5); p S.class_variable_get(:@@a), k.class_variables(false)
k.class_variable_set(:@@n, 5); p S.class_variables, k.class_variables(false)
p k.singleton_class.class_variables
begin; k.remove_class_variable(:@@a); rescue => e; p e.message; end
begin; k.class_variable_get(:@@zz); rescue => e; p e.message; end
begin; k.remove_class_variable(:@@zz); rescue => e; p e.message; end
o = S.new.singleton_class
p o.class_variables, o.class_variable_get(:@@a)
o.class_variable_set(:@@q, 1); p o.class_variables, S.class_variables
class Many; 20.times { |i| class_variable_set("@@v#{i}", i) }; end
p Many.class_variables; Many.remove_class_variable(:@@v3); p Many.class_variables
Many.class_variable_set(:@@v3, 1); p Many.class_variables.last
__END__
[:@@a, :@@b]
2
[:@@z, :@@y, :@@x, :@@w]
[:@@z, :@@x, :@@w]
[:@@s, :@@a]
[]
true
2
1
5
[]
[:@@s, :@@a]
[:@@n]
[:@@n]
"cannot remove @@a for #<Class:S>"
"uninitialized class variable @@zz in #<Class:S>"
"class variable @@zz not defined for #<Class:S>"
[:@@s, :@@a]
5
[:@@q, :@@s, :@@a]
[:@@s, :@@a]
[:@@v0, :@@v1, :@@v2, :@@v3, :@@v4, :@@v5, :@@v6, :@@v7, :@@v8, :@@v9, :@@v10, :@@v11, :@@v12, :@@v13, :@@v14, :@@v15, :@@v16, :@@v17, :@@v18, :@@v19]
[:@@v0, :@@v1, :@@v2, :@@v4, :@@v5, :@@v6, :@@v7, :@@v8, :@@v9, :@@v10, :@@v11, :@@v12, :@@v13, :@@v14, :@@v15, :@@v16, :@@v17, :@@v18, :@@v19]
:@@v3
