# The warning goes to `$stderr`, whatever that is, and `$VERBOSE = nil` turns
# it off.
require "stringio"

def warnings
  old = $stderr
  $stderr = StringIO.new
  yield
  $stderr.string.gsub(/^.*?:(\d+): /, 'line \1: ')
ensure
  $stderr = old
end

module Holder
  A = 1
  class Nested; end
end

puts warnings { Holder.const_set(:A, 2) }
puts warnings { Holder.const_set("A", 3) }
puts warnings { Holder::A = 4 }
puts warnings { Holder.const_set(:Nested, 5) }
puts warnings { Holder.const_set(:B, 1) }.inspect
puts warnings {
  old, $VERBOSE = $VERBOSE, nil
  Holder.const_set(:A, 6)
  $VERBOSE = old
}.inspect
p Holder::A
__END__
line 19: warning: already initialized constant Holder::A
line 15: warning: previous definition of A was here
line 20: warning: already initialized constant Holder::A
line 19: warning: previous definition of A was here
line 21: warning: already initialized constant Holder::A
line 20: warning: previous definition of A was here
line 22: warning: already initialized constant Holder::Nested
line 16: warning: previous definition of Nested was here
""
""
6
