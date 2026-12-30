# A parser class.
require "parslet"
class Digits < Parslet::Parser
  rule(:int) { match("[0-9]").repeat(1).as(:n) }
  root(:int)
end
p Digits.new.parse("12")
__END__
{n: "12"@0}
