# Ruby 4.1 adds `r`/`R` (LEB128), `^` (the current offset, unpack only), and
# `x!`/`@!` (pad to an alignment).
def try
  p yield
rescue StandardError => e
  puts "#{e.class}: #{e.message}"
end

ints = [0, 1, -1, 63, 64, -64, -65, 127, 128, 2**63, -(2**63), 2**64, -(2**70), 2**77]
ints.each do |n|
  s = [n].pack("r")
  p [n, s, s.unpack1("r") == n]
end
p [0, 300, 2**64].pack("R*"), [0, 300, 2**64].pack("R*").unpack("R*")
try { [-1].pack("R") }
p "\x81".unpack("r"), "\x01\x81".unpack("R3"), "\x01\x81".unpack("R*"), "".unpack1("R")

p "abcdef".unpack("a2^a^"), "abcdef".unpack("^a^", offset: 3)
try { [1].pack("^") }

p [1, 2, 3].pack("Cx!4lx!q!q"), [1, 2].pack("Cx!dC")
p "\x01\0\0\0\x02\0\0\0".unpack("Cx!lC"), "abcdefgh".unpack("x!4^ax!4^", offset: 1)
p "abcdefgh".unpack("@!4^a@!4^", offset: 1)
try { "abc".unpack("ax!4") }
__END__
[0, "\x00", true]
[1, "\x01", true]
[-1, "\x7F", true]
[63, "?", true]
[64, "\xC0\x00", true]
[-64, "\xC0\x7F", true]
[-65, "\xBF\x7F", true]
[127, "\xFF\x00", true]
[128, "\x80\x01", true]
[9223372036854775808, "\x80\x80\x80\x80\x80\x80\x80\x80\x80\x01", true]
[-9223372036854775808, "\x80\x80\x80\x80\x80\x80\x80\x80\x80\x7F", true]
[18446744073709551616, "\x80\x80\x80\x80\x80\x80\x80\x80\x80\x02", true]
[-1180591620717411303424, "\x80\x80\x80\x80\x80\x80\x80\x80\x80\x80\x7F", true]
[151115727451828646838272, "\x80\x80\x80\x80\x80\x80\x80\x80\x80\x80\x80\x01", true]
"\x00\xAC\x02\x80\x80\x80\x80\x80\x80\x80\x80\x80\x02"
[0, 300, 18446744073709551616]
ArgumentError: can't encode negative numbers in ULEB128
[nil]
[1, nil, nil]
[1]
nil
["ab", 2, "c", 3]
[3, "d", 4]
ArgumentError: unknown pack directive '^' in '^'
"\x01\x00\x00\x00\x02\x00\x00\x00\x03\x00\x00\x00\x00\x00\x00\x00"
"\x01\x00\x00\x00\x00\x00\x00\x00\x02"
[1, 2]
[1, "b", 5]
[4, "e", 8]
ArgumentError: x outside of string
