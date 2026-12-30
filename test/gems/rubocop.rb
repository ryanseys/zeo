# Source to a syntax tree.
require "rubocop"
p RuboCop::ProcessedSource.new("x = 1", 3.4).ast.type
__END__
:lvasgn
