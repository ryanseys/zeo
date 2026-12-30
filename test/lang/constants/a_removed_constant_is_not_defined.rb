# `defined?` asks when it runs, for a constant some `remove_const` names.
class Foo; def a = 1; end
def d = defined?(Foo)
p defined?(Foo), d
Object.send(:remove_const, :Foo)
p defined?(Foo), d, Object.const_defined?(:Foo)
Foo = 5
p defined?(Foo), Foo
Object.send(:remove_const, :Foo)
p defined?(Foo)
X = 1
p Object.send(:remove_const, :X), defined?(X), (X rescue $!.message)
X = 2
p X
__END__
"constant"
"constant"
nil
nil
false
"constant"
5
nil
1
nil
"uninitialized constant X"
2
