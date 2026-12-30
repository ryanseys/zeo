# An instance of `class S < Thread` IS the thread `Thread.current` answers in
# it: ivars, mixins, `super` and an `initialize` that starts it later.
module M; def value = [:m, super]; def zed = :zed; end
class S < Thread
  include M
  attr_accessor :a
  def initialize(a, &b)
    @a = a
    super() { b.call(self) }
  end
  def value = [:s, super]
  def hello = "hi #{a}"
end
class S2 < S
  def hello = super + "!"
end
t = S2.new(4) { |x| [x.class, x.hello, Thread.current.equal?(x), Thread.current.hello] }
p t.value, t.hello, t.zed, t.respond_to?(:zed), t.method(:hello).owner, t.method(:zed).owner
p S2.instance_methods(false), t.is_a?(S), S2.ancestors.take(4)
def t.sing = :sing
p t.sing
begin; t.nope; rescue NoMethodError => e; puts e.message.sub(/0x\h+/, "XX"); end
p t.public_send(:hello), t.instance_variables, t.join.equal?(t)
class S; def late = :late; end
p t.late
D = Class.new(Thread) { def dyn = :dyn; define_method(:dm) { :dm } }
d = D.new { 1 }
p d.dyn, d.dm, d.value
class U < Thread; def initialize(a); super() { a << 1 }; end; end
a=[]; t = U.new(a); t.join; p a, t.class
c = Class.new(Thread) { def initialize; end }
begin; c.new; rescue ThreadError => e; p e.message.sub(/#<.*?>/,''); end
c = Class.new(Thread) { def initialize; @a = 1; super { @a }; end; attr_reader :a }
t = c.new; p t.value, t.a
p S.start(1){|x| Thread.current.class}.value
__END__
[:s, [:m, [S2, "hi 4!", true, "hi 4!"]]]
"hi 4!"
:zed
true
S2
M
[:hello]
true
[S2, S, M, Thread]
:sing
undefined method 'nope' for #<S2:XX>
"hi 4!"
[:@a]
true
:late
:dyn
:dm
1
[1]
U
"uninitialized thread - check '#initialize'"
1
1
[:s, [:m, S]]
