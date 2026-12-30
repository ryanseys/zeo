# The two lines go to `$stderr`, whatever it is now, and `$VERBOSE = nil`
# turns them off.
require "stringio"

def warned
  saved = $stderr
  $stderr = StringIO.new
  yield
  $stderr.string.gsub(/^.*?:(?=\d+: )/, "")
ensure
  $stderr = saved
end

module M; end
M::A = 1
puts warned { M::A = 2 }
puts warned { M.const_set(:A, 3) }

# A name a `class` or `module` made is a constant like any other.
class M::C; end
puts warned { M::C = 1 }

# `m::A += 1` through a variable is a redefinition too.
m = M
puts warned { m::A += 1 }
p M::A

quiet = warned { $VERBOSE = nil; M::A = 9; $VERBOSE = false }
p quiet, M::A
__END__
16: warning: already initialized constant M::A
15: warning: previous definition of A was here
17: warning: already initialized constant M::A
16: warning: previous definition of A was here
21: warning: already initialized constant M::C
20: warning: previous definition of C was here
25: warning: already initialized constant M::A
17: warning: previous definition of A was here
4
""
9
