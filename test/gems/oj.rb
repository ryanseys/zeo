# A C extension that parses JSON.
require "oj"
p Oj.load("[1,2]")
__END__
[1, 2]
