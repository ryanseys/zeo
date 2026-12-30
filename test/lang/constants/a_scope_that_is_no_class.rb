# A scope that is no class, and private constants reached through one.
A = 1
S = "s"; N = nil; T = true
begin; class A::R; end; rescue TypeError => e; puts e.message; end
begin; module A::R; end; rescue TypeError => e; puts e.message; end
begin; class S::R; end; rescue TypeError => e; puts e.message.inspect; end
begin; module N::R; end; rescue TypeError => e; puts e.message; end
module M
  class P; end
  module Q; end
  V = 1
  private_constant :P, :Q, :V
  class P; def x = 1; end
  p P.new.x
end
begin; M::V; rescue NameError => e; puts e.message; end
class Inc; include M; def self.v = V; end
p Inc.v
begin; Inc::V; rescue NameError => e; puts e.message; end
begin; Inc.const_get(:V); rescue NameError => e; puts e.message; end
box = Module.new
box.const_set(:Foo, 1)
box.private_constant :Foo
user = Module.new { include box }
begin; user::Foo; rescue NameError => e; puts e.message.sub(/#<.*>/, "M"); end
def user.const_missing(n) = [:asked, n]
p user::Foo
__END__
1 is not a class/module
1 is not a class/module
"\"s\" is not a class/module"
nil is not a class/module
1
private constant M::V referenced
1
private constant M::V referenced
private constant M::Foo referenced
[:asked, :Foo]
