# `unpack` with a block yields each value and answers nil. `offset:` may count
# from the end, and `@` counts from the string's start whatever it was.
def try
  p yield
rescue StandardError => e
  puts "#{e.class}: #{e.message}"
end

got = []
p "abc".unpack("C*") { |v| got << v }, got
got.clear
"ab".unpack("C4") { |v| got << v }
p got, "ab".unpack("C4"), "".unpack1("C")

p "abcdef".unpack("a*", offset: -2), "abcdef".unpack1("a", offset: 6)
p "abcdef".unpack("@1a", offset: 3), "abcdef".unpack("a@a@2a", offset: 1), "abc".unpack("a@")
try { "abc".unpack("a", offset: 4) }
try { "abc".unpack("a", offset: -4) }
try { "abc".unpack("a", offset: nil) }

s = +"abcd"
try { s.unpack("C*") { s << "e" * 100 } }
f = +"CC"
try { "abcd".unpack(f) { f << "C" * 100 } }

p "\xff".b.unpack("C c"), ("\xff" * 8).unpack("QqJjN")
p "a \0b\0".unpack("Z*a"), "a \0b\0".unpack("Z4a"), "a \0 ".unpack("A*")
p "A3".unpack("H*b*B3").map { |v| [v, v.encoding] }
p "\xfd\xbf\xbf\xbf\xbf\xbf".unpack("U*")
try { "\xc0\x80".unpack("U") }
try { "\xe3\x81".unpack("U") }
try { "\x80".unpack("U") }
try { "YQ".unpack("m0") }
try { "YR==".unpack("m0") }
p "YQ==".unpack("m0"), "Y Q\n=x".unpack("ma"), "a=3Db=ZZ".unpack("M")
__END__
nil
[97, 98, 99]
[97, 98]
[97, 98, nil, nil]
nil
["ef"]
""
["b"]
["b", "a", "c"]
["a"]
ArgumentError: offset outside of string
ArgumentError: offset outside of string
TypeError: no implicit conversion of nil into Integer
RuntimeError: string modified
RuntimeError: format string modified
[255, nil]
[18446744073709551615, nil, nil, nil, nil]
["a ", "b"]
["a ", "\x00"]
["a"]
[["4133", #<Encoding:US-ASCII>], ["", #<Encoding:US-ASCII>], ["", #<Encoding:US-ASCII>]]
[2147483647]
ArgumentError: redundant UTF-8 sequence
ArgumentError: malformed UTF-8 character (expected 3 bytes, given 2 bytes)
ArgumentError: malformed UTF-8 character
ArgumentError: invalid base64
ArgumentError: invalid base64
["a"]
["a", "="]
["a=b=ZZ"]
