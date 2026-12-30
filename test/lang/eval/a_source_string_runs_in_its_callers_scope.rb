# A source String sees the caller's locals and every class around the call, and
# reports the file and line it is given.
module A; X = 1; class B; Y=2
 def f = [eval("X"), eval("Y")]
 def g(o) = o.instance_eval("X")
 def b = binding
 end; end
p A::B.new.f rescue p $!
p A::B.new.b.eval("X") rescue p $!
p A::B.new.g(3) rescue p $!
class R; Z = :rz; @@rv = 1; end
class C; Z = :cz; W = :cw; @@cv = :cv
 def loc(o); l = 5; r = o.instance_eval("l += 1; new_l = 3; [l, self.class, W, Z]"); [r, l]; end
 def ce(k); l = 5; k.class_eval("l += 1; def via; Z; end; [self, W, Z]") << l; end
 def cv(o) = o.instance_eval("@@cv")
 def ck(k) = k.class_eval("@@cv")
 def loc_line(o) = o.instance_eval("[__FILE__, __LINE__]", "f.rb", 40)
 def ce_line(o) = o.class_eval("[__FILE__, __LINE__]", "f.rb", 41)
end
c = C.new
p c.loc(R.new) rescue p $!
p c.ce(R) rescue p $!
p R.new.via rescue p $!
p c.cv(R.new) rescue p $!
p c.ck(R) rescue p $!
p c.loc_line(1), c.ce_line(R) rescue p $!
begin; Object.new.instance_eval("@@x"); rescue => e; p e; end
def t; yield; rescue Exception => e; puts "#{e.class}: #{e.message}"; end
t { 1.instance_eval("1", "a", 1, 2) }
t { 1.instance_eval("1", 3) }
t { 1.instance_eval("1", "f", "x") }
t { 1.instance_eval(1) }
t { 1.instance_eval("1") { 2 } }
t { String.class_eval("1", "a", 1, 2) }
t { String.class_eval("1") { 2 } }
t { String.class_eval }
o = Object.new
def o.instance_eval(s) = "mine #{s}"
p o.instance_eval("1")
s = R.new; s.singleton_class.const_set(:Z, :sz)
p s.instance_eval("Z")
p R.instance_eval("Z") rescue p $!.message
q = 10
R.class_eval("q += 1"); p q
R.class_eval "def #{:zed}(a) = a + 1", __FILE__, __LINE__
p R.new.zed(2), R.instance_method(:zed).source_location[1]
begin; R.class_eval "\nraise 'x'", "tmpl.erb", 10; rescue => e; p e.backtrace[0]; end
nl = 1
[1].each { |bv| 7.instance_eval("p [bv, nl, self]") }
R.instance_eval { def self.k = 1 }
p binding.local_variable_defined?(:new_l)
class Sub < R; def z2 = instance_eval("Z"); def s2 = instance_eval("self.class"); end
p Sub.new.z2, Sub.new.s2
__END__
[1, 2]
1
1
[[6, R, :cw, :rz], 6]
[R, :cw, :rz, 6]
:rz
:cv
#<NameError: uninitialized class variable @@cv in R>
["f.rb", 40]
["f.rb", 41]
#<RuntimeError: class variable access from toplevel>
ArgumentError: wrong number of arguments (given 4, expected 1..3)
TypeError: no implicit conversion of Integer into String
TypeError: no implicit conversion of String into Integer
TypeError: no implicit conversion of Integer into String
ArgumentError: wrong number of arguments (given 1, expected 0)
ArgumentError: wrong number of arguments (given 4, expected 1..3)
ArgumentError: wrong number of arguments (given 1, expected 0)
ArgumentError: wrong number of arguments (given 0, expected 1..3)
"mine 1"
:sz
"uninitialized constant #<Class:R>::Z"
11
3
45
"tmpl.erb:11:in '<main>'"
[1, 1, 7]
false
:rz
Sub
