# A `def` in a method's body defines a public method on the class the outer
# one was written in, whatever its own visibility, also in `Class.new { … }`.
class Q
  private
  def pv; def after_pv; 1; end; end
  public
  def go = pv
end
q = Q.new; q.go
p Q.private_instance_methods(false).sort, Q.public_instance_methods(false).sort
p q.after_pv
class R
  private def pv; def after_pv; 1; end; end
  def go = pv
  protected def pr; def after_pr = 2; end
  def go2 = pr
  private
  def self.sm; def after_sm = 3; end
end
r = R.new; r.go; r.go2; R.sm
p R.private_instance_methods(false).sort, R.public_instance_methods(false).sort, R.protected_instance_methods(false).sort
def top; def nested_top; 42; end; end
top
p Object.private_method_defined?(:top), Object.public_method_defined?(:nested_top)
p Object.new.nested_top rescue p $!.message
p Object.new.method(:nested_top).owner
module MF; module_function; def a; def b = 7; end; end
MF.a; p MF.respond_to?(:b), MF.instance_method(:b).owner, (MF.singleton_class.public_method_defined?(:b))
Q2 = Class.new { def new_def; def nested; :n; end; end; private; def pv; def after_pv; 1; end; end; public; def go = pv }
Q2.new.new_def; Q2.new.go; p Q2.new.public_methods(false).sort, Q2.private_instance_methods(false).sort
P = Class.new { private def pv; def after_pv; 1; end; end; public def go = pv }
P.new.go; p P.public_instance_methods(false).sort, P.private_instance_methods(false).sort
S = Class.new { private; def pv; def after_pv; 1; end; end;  }
S.new.send(:pv);  p S.public_instance_methods(false).sort, S.private_instance_methods(false).sort
m = Module.new { def self.sm; def from_sm = :sm; end; def im; def from_im = :im; end }
m.sm
o = Object.new.extend(m)
p o.from_sm, o.im, o.from_im, m.instance_methods.sort
def (o2 = Object.new).own; def from_own = :own; end
o2.own
p Object.new.from_own rescue p $!.class
__END__
[:pv]
[:after_pv, :go]
1
[:pv]
[:after_pr, :after_pv, :after_sm, :go, :go2]
[:pr]
true
true
42
Object
false
MF
false
[:after_pv, :go, :nested, :new_def]
[:pv]
[:after_pv, :go]
[:pv]
[:after_pv]
[:pv]
:sm
:from_im
:im
[:from_im, :from_sm, :im]
:own
