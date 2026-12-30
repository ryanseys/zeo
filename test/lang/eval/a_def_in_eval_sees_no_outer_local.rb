# A name in a `def` or a class body that `eval` compiles is never one of the
# caller's locals.
def z(&b) = Class.new(&b).new
p eval("v = :outer; [1].each { v }; z { def v = 1; def x = v }.x")
p eval("def m1; v = :outer; z { def v = 1; def x = v }.x; end; m1")
p eval("def m2; v = :outer; [1].each { v }; z { def v = 1; def x = v }.x; end; m2")
p eval("def m3; v = :outer; [1].each { v }; z { def v = 1; def x; [1].map { v }; end }.x; end; m3")
p eval("v = :outer; [1].each { v }; z { def v = 1; def x = defined?(v) }.x")
u = :top
p eval("u"), eval("[1].map { u }"), eval("def dd = u; begin; dd; rescue NameError; :none; end"), eval("defined?(u)")
p eval("class Class.new::KK; W = (u rescue :none); end; 1")
p eval("class Q; def m; v = :outer; [1].each { v }; Struct.new(:v) { def x = v }.new(:member).x; end; end; Q.new.m")
__END__
1
1
1
[1]
"method"
:top
[:top]
:none
"local-variable"
1
:member
