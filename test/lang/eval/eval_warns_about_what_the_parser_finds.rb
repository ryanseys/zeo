# `eval` warns through `$stderr` about what the parser finds, and `$VERBOSE`
# decides how much of it.
require 'stringio'
def cap(verbose)
  old, was = $stderr, $VERBOSE
  $stderr, $VERBOSE = StringIO.new, verbose
  yield
  $stderr.string.gsub(/^.*?eval at [^)]*\)/, "eval")
ensure
  $stderr, $VERBOSE = old, was
end
SOURCES = [
  "case 1\nwhen 1 then 1\nwhen 1 then 2\nend",
  "{a: 1, a: 2, 1.0 => 1, 1.0 => 2}",
  "x = 3; x == 3; 5",
  "proc { y = 1 }",
  "z = 1",
  "1 if 1..2",
  "x = 5 if 'str'; 1 if :s; 1 if /r/; 1 if /r\#{x}/",
  "[1].each { |a| b = a }",
  "if false; a = 1; end; a -1 if a",
]
SOURCES.each do |source|
  [nil, false, true].each { |verbose| puts cap(verbose) { eval(source) } }
end
2.times { puts cap(false) { eval("{k: 1, k: 2}") } }
module Warning; def self.warn(m, **) = print("hook ", m[/warning.*/m]); end
eval("{k: 1, k: 2}")
eval("\n\n{q: 1, q: 2}", binding, "named.rb", 40)
__END__


eval:3: warning: 'when' clause on line 3 duplicates 'when' clause on line 2 and is ignored

eval:1: warning: key :a is duplicated and overwritten on line 1
eval:1: warning: key 1.0 is duplicated and overwritten on line 1
eval:1: warning: key :a is duplicated and overwritten on line 1
eval:1: warning: key 1.0 is duplicated and overwritten on line 1


eval:1: warning: possibly useless use of == in void context







eval:1: warning: integer literal in flip-flop
eval:1: warning: integer literal in flip-flop
eval:1: warning: integer literal in flip-flop
eval:1: warning: integer literal in flip-flop

eval:1: warning: string literal in condition
eval:1: warning: regex literal in condition
eval:1: warning: string literal in condition
eval:1: warning: symbol literal in condition
eval:1: warning: regex literal in condition
eval:1: warning: regex literal in condition





eval:1: warning: '-' after local variable or literal is interpreted as binary operator even though it seems like unary operator
eval:1: warning: key :k is duplicated and overwritten on line 1
eval:1: warning: key :k is duplicated and overwritten on line 1
hook warning: key :k is duplicated and overwritten on line 1
hook warning: key :q is duplicated and overwritten on line 42
