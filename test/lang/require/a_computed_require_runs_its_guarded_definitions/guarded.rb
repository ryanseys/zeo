class WithModifier # it's
  def b = 2
  class << self
    def z = :z
  end
end if $on
unless defined?(Loaded)
  module NotTaken; end
else
  def taken = 3
  class Loaded::K; W = 4; end
end
if !$on then class AlsoNotTaken; end end
class Array; def extra_size = size; end unless [].respond_to?(:extra_size)
class << self; def self_def = 8; end if $on
def self.single = 9 if $on
include(Module.new { def included_method = 10 }) if $on
begin; class InBegin; A = 1; end; rescue; end
case 1 when 1 then class InCase; end end
x = (class AsValue; self; end)
p x, defined?(WithModifier), WithModifier.z, WithModifier.new.b, defined?(NotTaken), taken, Loaded::K::W, defined?(AlsoNotTaken), [1].extra_size, self_def, single, included_method, InBegin::A, InCase
class WithRescue
  raise "x"
rescue => e
  p e, self
ensure
  p :ens
end
while true do class InLoop; end; break end
p InLoop
module ModuleFunctions; private; def self.a = 1; def b = 2; end
p ModuleFunctions.private_instance_methods
