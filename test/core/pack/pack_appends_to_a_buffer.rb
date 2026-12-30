# `buffer:` appends in place and answers the buffer itself. `@` counts from the
# buffer's start, and `X` can back up into what it already held.
def try
  p yield
rescue StandardError => e
  puts "#{e.class}: #{e.message}"
end

b = +"head"
p [1].pack("C", buffer: b).equal?(b), b, b.encoding
p ["zz"].pack("@6a*", buffer: +"abc")
p ["zz"].pack("@1a*", buffer: +"abc")
p ["zz"].pack("X2a*", buffer: +"abc")
p [1].pack("x!4C", buffer: +"abc"), [1].pack("@!4C", buffer: +"abc")
p ["a"].pack("m", buffer: +"abc").encoding
p [0x3042].pack("U", buffer: "abc".b).encoding
p [1].pack("C", buffer: nil)
try { [1].pack("C", buffer: [1]) }
try { [1].pack("C", buffer: "x".freeze) }
try { [b].pack("a*", buffer: b) }
try { [1].pack("X9", buffer: +"abc") }
# What was packed before an error stays.
c = +"c"
try { [1, 2].pack("CCC", buffer: c) }
p c
try { [1].pack("C", bufer: b) }
__END__
true
"head\u0001"
#<Encoding:UTF-8>
"abc\u0000\u0000\u0000zz"
"azz"
"azz"
"abc\u0001"
"abc\u0000\u0001"
#<Encoding:US-ASCII>
#<Encoding:UTF-8>
"\x01"
TypeError: buffer must be String, not Array
FrozenError: can't modify frozen String: "x"
ArgumentError: cannot pack buffer object into itself
ArgumentError: X outside of string
ArgumentError: too few arguments
"c\u0001\u0002"
ArgumentError: unknown keyword: :bufer
