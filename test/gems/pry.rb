# Loading it, and its highlighter.
require "pry"
p Pry::Code("x=1").to_s
__END__
"x=1\n"
