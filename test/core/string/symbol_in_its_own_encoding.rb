# A symbol keeps the bytes and encoding of the string it was made from, and
# answers for them, not for what they would be in UTF-8.
def show
  p yield
rescue => e
  puts "#{e.class}: #{e.message}"
end

syms = ["foo\xa4".b, "é", "é".encode("ISO-8859-1"), "あい".encode("EUC-JP"), "a\0b", "a b", "+", ""].map(&:to_sym)
syms.each do |s|
  show { s }
  show { { s => 1 } }
  show { [s.length, s.encoding, s[0], s[-1], s.slice(0, 2)] }
  show { [s.upcase, s.downcase, s.capitalize, s.swapcase, s.succ] }
  show { syms.map { |o| [s <=> o, s.casecmp(o), s.casecmp?(o)] } }
end
show { "あい".encode("UTF-16BE").to_sym }
show { "あい".encode("UTF-16BE").to_sym.end_with?("い".encode("UTF-16BE")) }
show { "あい".encode("UTF-16BE").to_sym.end_with?("い") }
show { "あい".encode("EUC-JP").to_sym.start_with?("あ".encode("EUC-JP")) }
show { "é".encode("ISO-8859-1").to_sym.upcase(:ascii) }
__END__
:"foo\xA4"
{"foo\xA4": 1}
[4, #<Encoding:BINARY (ASCII-8BIT)>, "f", "\xA4", "fo"]
[:"FOO\xA4", :"foo\xA4", :"Foo\xA4", :"FOO\xA4", :"fop\xA4"]
[[0, 0, true], [-1, nil, nil], [-1, nil, nil], [-1, nil, nil], [1, 1, false], [1, 1, false], [1, 1, false], [1, 1, false]]
:é
{é: 1}
[1, #<Encoding:UTF-8>, "é", "é", "é"]
[:É, :é, :É, :É, :ê]
[[1, nil, nil], [0, 0, true], [-1, nil, nil], [1, nil, nil], [1, 1, false], [1, 1, false], [1, 1, false], [1, 1, false]]
:"\xE9"
{"\xE9": 1}
[1, #<Encoding:ISO-8859-1>, "\xE9", "\xE9", "\xE9"]
[:"\xC9", :"\xE9", :"\xC9", :"\xC9", :"\xEA"]
[[1, nil, nil], [1, nil, nil], [0, 0, true], [1, nil, nil], [1, 1, false], [1, 1, false], [1, 1, false], [1, 1, false]]
:"\x{A4A2}\x{A4A4}"
{"\x{A4A2}\x{A4A4}": 1}
[2, #<Encoding:EUC-JP>, "\x{A4A2}", "\x{A4A4}", "\x{A4A2}\x{A4A4}"]
[:"\x{A4A2}\x{A4A4}", :"\x{A4A2}\x{A4A4}", :"\x{A4A2}\x{A4A4}", :"\x{A4A2}\x{A4A4}", :"\x{A4A2}\x{A4A5}"]
[[1, nil, nil], [-1, nil, nil], [-1, nil, nil], [0, 0, true], [1, 1, false], [1, 1, false], [1, 1, false], [1, 1, false]]
:"a\x00b"
{"a\x00b": 1}
[3, #<Encoding:US-ASCII>, "a", "b", "a\x00"]
[:"A\x00B", :"a\x00b", :"A\x00b", :"A\x00B", :"a\x00c"]
[[-1, -1, false], [-1, -1, false], [-1, -1, false], [-1, -1, false], [0, 0, true], [-1, -1, false], [1, 1, false], [1, 1, false]]
:"a b"
{"a b": 1}
[3, #<Encoding:US-ASCII>, "a", "b", "a "]
[:"A B", :"a b", :"A b", :"A B", :"a c"]
[[-1, -1, false], [-1, -1, false], [-1, -1, false], [-1, -1, false], [1, 1, false], [0, 0, true], [1, 1, false], [1, 1, false]]
:+
{"+": 1}
[1, #<Encoding:US-ASCII>, "+", "+", "+"]
[:+, :+, :+, :+, :","]
[[-1, -1, false], [-1, -1, false], [-1, -1, false], [-1, -1, false], [-1, -1, false], [-1, -1, false], [0, 0, true], [1, 1, false]]
:""
{"": 1}
[0, #<Encoding:US-ASCII>, nil, nil, ""]
[:"", :"", :"", :"", :""]
[[-1, -1, false], [-1, -1, false], [-1, -1, false], [-1, -1, false], [-1, -1, false], [-1, -1, false], [-1, -1, false], [0, 0, true]]
:"\u3042\u3044"
true
Encoding::CompatibilityError: incompatible character encodings: UTF-16BE and UTF-8
true
:"\xE9"
