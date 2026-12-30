# mkmf.rb includes itself at top level, so every class of an extconf.rb would
# otherwise list mkmf's constants as its own.
module Mk; KFG = 1; end
include Mk
class A; X = 1; end
class B < A; Y = 2; end
p A.constants, B.constants, B.constants(false)
p Mk.constants
p Object.constants.include?(:KFG), Class.constants.include?(:KFG)
p A.const_get(:KFG)
module M2; Z = 3; include Mk; end
p M2.constants.sort
p Object.constants(false).include?(:KFG), BasicObject.constants.include?(:KFG)

__END__
[:X]
[:Y, :X]
[:Y]
[:KFG]
true
false
1
[:KFG, :Z]
false
false
