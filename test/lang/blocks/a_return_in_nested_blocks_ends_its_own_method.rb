# A `return` in a block ends the method, or the lambda, the block was written
# in, whatever other methods and lambdas are running in between.
def foo; r = yield; [1].each { return :foo_ret if r == :never }; :foo; end
def m; foo { [1].each { return :m } }; :end; end
p m
def m2; foo { [1].each { |x| [2].each { return :m2 } } }; :end; end
p m2
def lam; ->{ yield }.call; :lam; end
def b1 = lam { return 1 }
def b2; x = lam { break 5 }; [:b2, x]; end
p b1, b2
def b3; x = lam { [1].each { break 6 }; 7 }; [:b3, x]; end
p b3
def d1; l = ->(x) { [1].each { return x }; :no }; [l.call(1), l.call(2)]; end
p d1
def d2; l = ->{ pr = proc { return 3 }; pr.call; :no }; [l.call, :after]; end
p d2
def d3; pr = proc { return 3 }; l = ->{ pr.call; :no }; [l.call, :after]; end
p d3
def mk = ->{ proc { return 4 } }
begin; mk.call.call; rescue LocalJumpError => e; p e.message, e.reason; end
def d4; l = ->{ begin; return 5; ensure; p :ens; end }; [l.call, 1]; end
p d4
def d5; [1, 2].each { |x| ->{ [3].each { return x } }.call }; :end; end
p d5
def d6; [1].map { |x| next x + 1; 9 }.each { |y| return y }; end
p d6
class Dm
  define_method(:a) { [1].each { return :in }; :out }
  define_method(:b) { |&k| k.call; :out }
  def c = (b { return :c }; :after)
  define_method(:d) { ->{ return 1 }.call; [2].each { |x| return x }; :out }
end
d = Dm.new
p d.a, d.c, d.d
def e1; yield_self { return :ys }; :no; end
def e2; Thread.new { ->{ return 1 }.call }.value; end
def e3; [3,1,2].sort_by { |x| return x }; end
def e4; catch(:x) { return :c }; :no; end
def e5; Hash.new { |h, k| return k }[:kk]; :no; end
p e1, e2, e3, e4, e5
def e6; lambda { |&b| b.call }.call { return :e6 }; :no; end
p e6
def e7; l = lambda { |x| x.each { |y| lambda { return y }.call; return y * 10 } }; [l.call([1,2])]; end
p e7
def e8; x = [1,2].each { |v| lam { break } ; break v }; [x]; end
p e8
def lw; l = ->{ i = 0; while true; i += 1; break i if i > 2; end }; [l.call]; end
p lw
def lb; l = ->{ break 7; 8 }; [l.call]; end
p lb
def send_it(&b) = ->(&c) { c.call }.call(&b)
def e9; send_it { return :e9 }; :no; end
p e9
def e10; send_it { break :x }; end
begin; p e10; rescue LocalJumpError; p $!.message; end
__END__
:m
:m2
1
[:b2, 5]
[:b3, :lam]
[1, 2]
[3, :after]
3
"unexpected return"
:return
:ens
[5, 1]
:end
2
:in
:c
2
:ys
1
3
:c
:kk
:e6
[10]
[1]
[3]
[7]
:e9
:x
