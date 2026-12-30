# Two method objects are equal when they are one DEFINITION: an alias and its
# source, a core method and its second name, one method fetched from two classes.
class A; def x = 1; def w = 2; alias y x; alias_method :z, :y; end
class B < A; alias bx x; alias_method :bz, :z; def w = 3; end
class C < A; end
def t(l); puts "#{l}: #{yield}"; rescue => e; puts "#{l}: #{e.class} #{e.message}"; end
im = ->(c, n) { c.instance_method(n) }
t('im[A,:x] == im[A,:y]') { im[A,:x] == im[A,:y] }
t('im[A,:x] == im[A,:z]') { im[A,:x] == im[A,:z] }
t('im[B,:x] == im[B,:bx]') { im[B,:x] == im[B,:bx] }
t('im[A,:x] == im[B,:bx]') { im[A,:x] == im[B,:bx] }
t('im[B,:bz] == im[B,:bx]') { im[B,:bz] == im[B,:bx] }
t('im[B,:x] == im[A,:x]') { im[B,:x] == im[A,:x] }
t('im[B,:w] == im[A,:w]') { im[B,:w] == im[A,:w] }
t('im[B,:w] == im[B,:w].super_method') { im[B,:w] == im[B,:w].super_method }
t('im[A,:x] == A.new.method(:x)') { im[A,:x] == A.new.method(:x) }
t('b = B.new; b.method(:x) == b.method(:bx)') { b = B.new; b.method(:x) == b.method(:bx) }
t('b = B.new; b.method(:bz) == b.method(:bx)') { b = B.new; b.method(:bz) == b.method(:bx) }
t('im[A,:x].hash == im[A,:y].hash') { im[A,:x].hash == im[A,:y].hash }
t('im[B,:x].hash == im[A,:x].hash') { im[B,:x].hash == im[A,:x].hash }
t('im[Array,:map] == im[Array,:collect]') { im[Array,:map] == im[Array,:collect] }
t('im[Array,:map].hash == im[Array,:collect].hash') { im[Array,:map].hash == im[Array,:collect].hash }
t('[1].method(:map) == [1].method(:collect)') { [1].method(:map) == [1].method(:collect) }
t('a=[1]; a.method(:map) == a.method(:collect)') { a=[1]; a.method(:map) == a.method(:collect) }
t('a=[1]; a.method(:map).hash == a.method(:collect).hash') { a=[1]; a.method(:map).hash == a.method(:collect).hash }
t('a=[1]; a.method(:map).eql? a.method(:collect)') { a=[1]; a.method(:map).eql? a.method(:collect) }
t('im[Array,:map] == im[Enumerable,:map]') { im[Array,:map] == im[Enumerable,:map] }
t('im[Array,:each_slice] == im[Enumerable,:each_slice]') { im[Array,:each_slice] == im[Enumerable,:each_slice] }
t('im[Array,:append].inspect') { im[Array,:append].inspect }
t('im[Array,:append].original_name') { im[Array,:append].original_name }
t('im[Array,:collect].original_name') { im[Array,:collect].original_name }
class R; def x = 1; alias y x; end
old = im[R,:x]
class R; def x = 5; end
t('old == im[R,:x]') { old == im[R,:x] }
t('old == im[R,:y]') { old == im[R,:y] }
p old
class A; define_method(:dm, instance_method(:w)); define_method(:pr) { 1 }; alias pr2 pr; end
t('im[A,:dm] == im[A,:w]') { im[A,:dm] == im[A,:w] }
t('im[A,:pr] == im[A,:pr2]') { im[A,:pr] == im[A,:pr2] }
t('29') { im[A,:dm].inspect.sub(/0x\h+/,'') }
class A; attr_reader :q; alias q2 q; attr_accessor :s; end
t('im[A,:q] == im[A,:q2]') { im[A,:q] == im[A,:q2] }
t('im[A,:q] == im[A,:s]') { im[A,:q] == im[A,:s] }
class D; def self.a = 1; class << self; alias b a; end; end
t('D.method(:a) == D.method(:b)') { D.method(:a) == D.method(:b) }
t('D.singleton_class.instance_method(:a) == D.singleton_class.instance_method(:b)') { D.singleton_class.instance_method(:a) == D.singleton_class.instance_method(:b) }
o = Object.new; def o.a = 1; class << o; alias b a; end
t('o.method(:a) == o.method(:b)') { o.method(:a) == o.method(:b) }
t('Kernel.method(:format) == Kernel.method(:sprintf)') { Kernel.method(:format) == Kernel.method(:sprintf) }
t('im[Kernel,:format] == im[Kernel,:sprintf]') { im[Kernel,:format] == im[Kernel,:sprintf] }
t('im[A,:x].dup == im[A,:x]') { im[A,:x].dup == im[A,:x] }
t('im[A,:x] == im[A,:x].bind(A.new).unbind') { im[A,:x] == im[A,:x].bind(A.new).unbind }
t('im[A,:w] == 5') { im[A,:w] == 5 }
t('im[Kernel,:is_a?] == im[String,:kind_of?]') { im[Kernel,:is_a?] == im[String,:kind_of?] }
module M; def m = 1; alias n m; end
class E; include M; end
t('im[E,:m] == im[M,:n]') { im[E,:m] == im[M,:n] }
t('im[Class.new{def x() = 1},:x] == im[Class.new{def x() = 1},:x]') { im[Class.new{def x() = 1},:x] == im[Class.new{def x() = 1},:x] }
class A; private :w; end
class C; private :x; public :w; end
t('im[C,:x] == im[A,:x]') { im[C,:x] == im[A,:x] }
t('im[C,:x].owner') { im[C,:x].owner }
__END__
im[A,:x] == im[A,:y]: true
im[A,:x] == im[A,:z]: true
im[B,:x] == im[B,:bx]: true
im[A,:x] == im[B,:bx]: true
im[B,:bz] == im[B,:bx]: true
im[B,:x] == im[A,:x]: true
im[B,:w] == im[A,:w]: false
im[B,:w] == im[B,:w].super_method: false
im[A,:x] == A.new.method(:x): false
b = B.new; b.method(:x) == b.method(:bx): true
b = B.new; b.method(:bz) == b.method(:bx): true
im[A,:x].hash == im[A,:y].hash: true
im[B,:x].hash == im[A,:x].hash: true
im[Array,:map] == im[Array,:collect]: true
im[Array,:map].hash == im[Array,:collect].hash: true
[1].method(:map) == [1].method(:collect): false
a=[1]; a.method(:map) == a.method(:collect): true
a=[1]; a.method(:map).hash == a.method(:collect).hash: true
a=[1]; a.method(:map).eql? a.method(:collect): true
im[Array,:map] == im[Enumerable,:map]: false
im[Array,:each_slice] == im[Enumerable,:each_slice]: true
im[Array,:append].inspect: #<UnboundMethod: Array#append(push)(*)>
im[Array,:append].original_name: push
im[Array,:collect].original_name: collect
old == im[R,:x]: false
old == im[R,:y]: true
#<UnboundMethod: R#x() core/method/an_alias_equals_its_source.rb:32>
im[A,:dm] == im[A,:w]: true
im[A,:pr] == im[A,:pr2]: true
29: #<UnboundMethod: A#dm(w)() core/method/an_alias_equals_its_source.rb:3>
im[A,:q] == im[A,:q2]: true
im[A,:q] == im[A,:s]: false
D.method(:a) == D.method(:b): true
D.singleton_class.instance_method(:a) == D.singleton_class.instance_method(:b): true
o.method(:a) == o.method(:b): true
Kernel.method(:format) == Kernel.method(:sprintf): true
im[Kernel,:format] == im[Kernel,:sprintf]: true
im[A,:x].dup == im[A,:x]: true
im[A,:x] == im[A,:x].bind(A.new).unbind: true
im[A,:w] == 5: false
im[Kernel,:is_a?] == im[String,:kind_of?]: true
im[E,:m] == im[M,:n]: true
im[Class.new{def x() = 1},:x] == im[Class.new{def x() = 1},:x]: false
im[C,:x] == im[A,:x]: true
im[C,:x].owner: C
