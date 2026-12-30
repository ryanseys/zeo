# An exception's text is its message, whichever way its class was made. `p` and
# interpolation missed the native `inspect` and `to_s` of a class built by
# `Class.new`, and printed an address.

Minted = Class.new(StandardError)
p Minted.new("text"), [Minted.new("text")]
puts Minted.new("text"), "#{Minted.new("text")}"
p Minted.new

WithDefault = Class.new(StandardError) { def initialize(message = "default") = super }
p WithDefault.new

begin
  raise WithDefault
rescue => e
  p e, e.message
end

OwnText = Class.new(StandardError) { def to_s = "own" }
p OwnText.new
puts OwnText.new
OwnInspect = Class.new(StandardError) { def inspect = "inspected" }
p OwnInspect.new

p Class.new(OwnText) { def message = "message only" }.new.inspect.sub(/0x\h+/, "XX")

eval 'class FromEval < StandardError; def initialize(m = "eval") = super; end; p FromEval.new'
__END__
#<Minted: text>
[#<Minted: text>]
text
text
#<Minted: Minted>
#<WithDefault: default>
#<WithDefault: default>
"default"
#<OwnText: own>
own
inspected
"#<#<Class:XX>: own>"
#<FromEval: eval>
