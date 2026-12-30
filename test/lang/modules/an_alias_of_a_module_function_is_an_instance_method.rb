# `module_function :m` leaves two copies of `m`: a private instance method and
# a public method of the module. `alias` copies the instance one.
module A
  def ident = 1
  module_function :ident
  alias ident2 ident
  alias ident3 ident
  module_function :ident3
end
p A.private_instance_methods.sort, A.singleton_methods.sort
p A.instance_method(:ident2)&.name
begin; A.ident2; rescue NoMethodError; puts $!.message; end
p A.ident3
module V
  include A
  extend self
  class << self; public(*%i[ident ident2 ident3]); end
end
p V.ident, V.ident2, V.ident3
class C; include A; def run = [ident, ident2, ident3]; end
p C.new.run
module B
  module_function
  def a = :a
  alias b a
end
p B.a, B.private_instance_methods.sort, B.respond_to?(:b)
class D
  class << self
    def x = :x
    alias y x
  end
  def self.z = :z
end
p D.y
__END__
[:ident, :ident2, :ident3]
[:ident, :ident3]
:ident2
undefined method 'ident2' for module A
1
1
1
1
[1, 1, 1]
:a
[:a, :b]
false
:x
