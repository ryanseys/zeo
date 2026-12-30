# A definition under an `if` runs when the `if` says so, and what the guard asks
# about is the running program. A file compiled while the program runs knows
# only its own source, so zeo decided `defined?(Loaded)` was false from that
# alone, and lost the source text of a class written `class C ... end if x`.

$on = true
module Loaded; end

require File.join(__dir__, "a_computed_require_runs_its_guarded_definitions", "guarded")
__END__
AsValue
"constant"
:z
2
nil
3
4
nil
1
8
9
10
1
InCase
#<RuntimeError: x>
WithRescue
:ens
InLoop
[:b]
