# A template may hold blanks and `#` comments. Anything else it does not know is
# an error, raised only once the walk reaches it.
def try
  p yield
rescue StandardError => e
  puts "#{e.class}: #{e.message}"
end

try { [1, 2].pack("C # one\n n # two") }
try { "\x01\x00\x02".unpack("C # one\n n # two") }
try { ["a"].pack("aK") }
try { [1].pack("C\0") }
try { [1].pack("C\u3042") }
try { "a".unpack("K") }
try { "a".unpack1("aK") }
try { [:x].pack("CK") }
try { [1].pack("%") }
try { [1].pack("C!") }
try { [1].pack("n<") }
try { [1].pack("s<>") }
try { [1].pack("C99999999999999999999") }
try { [1].pack("C".encode("UTF-16LE")) }
try { [1].pack("x!K") }
try { [1].pack("x!") }
try { [1].pack("x!0") }
try { "abc".unpack("@!l<") }
__END__
"\x01\x00\x02"
[1, 2]
ArgumentError: unknown pack directive 'K' in 'aK'
ArgumentError: unknown pack directive '\x00' in 'C\0'
ArgumentError: unknown pack directive '\xe3' in 'Cあ'
ArgumentError: unknown unpack directive 'K' in 'K'
"a"
TypeError: no implicit conversion of Symbol into Integer
ArgumentError: % is not supported
ArgumentError: '!' allowed only after types sSiIlLqQjJ
ArgumentError: '<' allowed only after types sSiIlLqQjJ
RangeError: Can't use both '<' and '>'
RangeError: pack length too big
Encoding::CompatibilityError: ASCII incompatible encoding: UTF-16LE
ArgumentError: unknown alignment directive 'K' in 'x!K'
ArgumentError: missing alignment
RangeError: invalid alignment
ArgumentError: endian modifier is not allowed for alignment
