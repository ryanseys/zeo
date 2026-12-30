# `StringIO.new` reads its mode and keywords as `open` does.
require "stringio"

def try
  p yield
rescue StandardError => e
  puts "#{e.class}: #{e.message}"
end

try { StringIO.new(+"abc", mode: "w").string }
try { StringIO.new(+"abc", "r", mode: "w") }
try { StringIO.new(+"abc", "q") }
try { StringIO.new(+"abc", File::RDWR | File::TRUNC).string }
try { StringIO.new(+"abc", "rt", binmode: true) }
try { StringIO.new(+"abc", "rb", binmode: true) }
try { StringIO.new(+"abc", "r", 1) }
try { StringIO.new(1) }
[["r:iso-8859-1"], ["rb"], [{binmode: true}], [{encoding: "sjis"}], ["r", {encoding: "sjis"}]].each do |mode|
  options = mode.last.is_a?(Hash) ? mode.pop : {}
  io = StringIO.new(+"h\u00e9", *mode, **options)
  p [mode, options, io.external_encoding, io.internal_encoding, io.getc, io.read.encoding]
end

# A byte order mark names the encoding, and is not part of the text.
io = StringIO.new(+"\uFEFFabc")
p io.set_encoding_by_bom, io.read
io = StringIO.new("\xFF\xFEa\0".b, "rb:BOM|utf-8")
p io.external_encoding, io.read
p StringIO.new(+"abc").set_encoding_by_bom

io = StringIO.new(+"\u3042\u3044")
io.set_encoding("euc-jp")
p io.string.encoding, io.external_encoding
io.set_encoding(nil)
p io.external_encoding, io.getc

# Text is converted on the way in, and what cannot be is refused.
io = StringIO.new("".encode("utf-16le"))
io.write "ab"
p io.string
io = StringIO.new((+"\u3042").encode("euc-jp"))
io.seek(0, IO::SEEK_END)
io.write "\u3044"
p io.string, io.string.valid_encoding?
io = StringIO.new((+"\xE9").force_encoding("iso-8859-1"))
io.seek(0, IO::SEEK_END)
try { io.write "\u3042" }

io = StringIO.new(+"\u3042b")
p io.each_char.to_a, io.rewind, io.each_codepoint.to_a, io.rewind, io.each_byte.to_a
io.rewind
io.getbyte
p io.getc
io.ungetc 0x3044
p io.string
__END__
""
ArgumentError: mode specified twice
ArgumentError: invalid access mode q
""
ArgumentError: both textmode and binmode specified
ArgumentError: binmode specified twice
ArgumentError: wrong number of arguments (given 3, expected 0..2)
TypeError: no implicit conversion of Integer into String
[["r:iso-8859-1"], {}, #<Encoding:ISO-8859-1>, nil, "h", #<Encoding:ISO-8859-1>]
[["rb"], {}, #<Encoding:BINARY (ASCII-8BIT)>, nil, "h", #<Encoding:BINARY (ASCII-8BIT)>]
[[], {binmode: true}, #<Encoding:UTF-8>, nil, "h", #<Encoding:UTF-8>]
[[], {encoding: "sjis"}, #<Encoding:UTF-8>, nil, "h", #<Encoding:UTF-8>]
[["r"], {encoding: "sjis"}, #<Encoding:Windows-31J>, nil, "h", #<Encoding:Windows-31J>]
#<Encoding:UTF-8>
"abc"
#<Encoding:UTF-16LE>
"a"
nil
#<Encoding:EUC-JP>
#<Encoding:EUC-JP>
#<Encoding:UTF-8>
"あ"
"ab"
"\x{A4A2}\x{A4A4}"
true
Encoding::CompatibilityError: incompatible character encodings: ISO-8859-1 and UTF-8
["あ", "b"]
0
[12354, 98]
0
[227, 129, 130, 98]
"\x81"
"い\x82b"
