# A magic encoding comment covers the file it is in and no other: not the file
# that requires it, nor one required after it.
require_relative "each_file_has_its_own_script_encoding/binary"
require_relative "each_file_has_its_own_script_encoding/ascii"
BinaryFile.report
AsciiFile.report
p __ENCODING__, "main".encoding, "\xE3\x81\x82", "\xFF".encoding
__END__
#<Encoding:BINARY (ASCII-8BIT)>
[["\xE3\x81\x82", #<Encoding:BINARY (ASCII-8BIT)>], ["plain", #<Encoding:BINARY (ASCII-8BIT)>], ["", #<Encoding:BINARY (ASCII-8BIT)>]]
[["あ", #<Encoding:UTF-8>], ["あい 1", #<Encoding:UTF-8>], ["x1", #<Encoding:BINARY (ASCII-8BIT)>]]
false
false
true
#<Encoding:BINARY (ASCII-8BIT)>
#<Encoding:US-ASCII>
[["plain", #<Encoding:US-ASCII>, true], ["\xFF", #<Encoding:BINARY (ASCII-8BIT)>, true], ["あ", #<Encoding:UTF-8>, true], ["a1b", #<Encoding:US-ASCII>, false]]
true
true
#<Encoding:UTF-8>
#<Encoding:UTF-8>
"あ"
#<Encoding:UTF-8>
