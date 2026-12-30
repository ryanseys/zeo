# The bit methods 4.1 added: a string as a run of bits, read from either end
# of each byte.
def show
  p yield
rescue => e
  puts "#{e.class}: #{e.message}"
end

s = "\x0f\xa5\x01".b
[true, false, nil].each do |lsb|
  o = lsb.nil? ? {} : { lsb_first: lsb }
  show { (0..23).map { |i| s.bit_set?(i, **o) ? 1 : 0 }.join }
  [[0], [-1], [24], [-25], [3, 7], [20, 9], [-4, 4], [0, 24], [0, 0], [24, 1], [2..9], [2...], [..5], [-3..], [30..31], [1, -1]].each do |args|
    show { [:get, args, s.bit_get(*args, **o)] }
    show { [:count, args, s.bit_count(*args, **o)] }
    show { [:index, args, s.bit_index(1, *args, **o), s.bit_index(0, *args, **o)] }
    %i[bit_set bit_clear bit_flip].each do |m|
      show { t = s.dup; r = t.send(m, *args, **o); [m, args, t, r.equal?(t)] }
    end
  end
  show { t = s.dup; t.bit_put(1, true, **o); t }
  show { t = s.dup; t.bit_put(1, 0, **o); t }
  show { t = s.dup; t.bit_put(4, 0b1011, 9, **o); t }
  show { t = s.dup; t.bit_put(4..9, 0b1011, **o); t }
  show { t = s.dup; t.bit_put(4, 2**20, 9, **o); t }
end
show { s.bit_count }
show { s.bit_get("a") }
show { s.bit_index(2) }
show { s.dup.freeze.bit_set(0) }

show { "\x0f\xf0".b.bitwise_and("\x3c\x3c".b) }
show { "\x0f\xf0".b.bitwise_or("\x3c\x3c".b) }
show { "\x0f\xf0".b.bitwise_xor("\x3c\x3c".b) }
show { "\x0f\xf0".b.bitwise_not }
show { "ab".bitwise_and("a") }
show { "ab".bitwise_and(1) }
show { "é".bitwise_not.encoding }
%i[bitwise_and! bitwise_or! bitwise_xor!].each { |m| show { t = +"ab"; [t.send(m, "cd").equal?(t), t] } }
show { t = +"ab"; [t.bitwise_not!.equal?(t), t] }
__END__
"111100001010010110000000"
[:get, [0], 1]
ArgumentError: no bit length given
[:index, [0], 0, 4]
[:bit_set, [0], "\x0F\xA5\x01", true]
[:bit_clear, [0], "\x0E\xA5\x01", true]
[:bit_flip, [0], "\x0E\xA5\x01", true]
IndexError: bit offset -1 out of string
ArgumentError: no bit length given
IndexError: bit offset -1 out of string
IndexError: bit offset -1 out of string
IndexError: bit offset -1 out of string
IndexError: bit offset -1 out of string
[:get, [24], nil]
ArgumentError: no bit length given
[:index, [24], nil, nil]
IndexError: bit offset 24 out of string
IndexError: bit offset 24 out of string
IndexError: bit offset 24 out of string
IndexError: bit offset -25 out of string
ArgumentError: no bit length given
IndexError: bit offset -25 out of string
IndexError: bit offset -25 out of string
IndexError: bit offset -25 out of string
IndexError: bit offset -25 out of string
[:get, [3, 7], 33]
[:count, [3, 7], 2]
[:index, [3, 7], 3, 4]
[:bit_set, [3, 7], "\xFF\xA7\x01", true]
[:bit_clear, [3, 7], "\a\xA4\x01", true]
[:bit_flip, [3, 7], "\xF7\xA6\x01", true]
[:get, [20, 9], nil]
[:count, [20, 9], 0]
[:index, [20, 9], nil, 20]
IndexError: bit offset 20 with length 9 out of string
IndexError: bit offset 20 with length 9 out of string
IndexError: bit offset 20 with length 9 out of string
IndexError: bit offset -4 out of string
IndexError: bit offset -4 out of string
IndexError: bit offset -4 out of string
IndexError: bit offset -4 out of string
IndexError: bit offset -4 out of string
IndexError: bit offset -4 out of string
[:get, [0, 24], 107791]
[:count, [0, 24], 9]
[:index, [0, 24], 0, 4]
[:bit_set, [0, 24], "\xFF\xFF\xFF", true]
[:bit_clear, [0, 24], "\x00\x00\x00", true]
[:bit_flip, [0, 24], "\xF0Z\xFE", true]
[:get, [0, 0], 0]
[:count, [0, 0], 0]
[:index, [0, 0], nil, nil]
[:bit_set, [0, 0], "\x0F\xA5\x01", true]
[:bit_clear, [0, 0], "\x0F\xA5\x01", true]
[:bit_flip, [0, 0], "\x0F\xA5\x01", true]
[:get, [24, 1], nil]
[:count, [24, 1], 0]
[:index, [24, 1], nil, nil]
IndexError: bit offset 24 with length 1 out of string
IndexError: bit offset 24 with length 1 out of string
IndexError: bit offset 24 with length 1 out of string
[:get, [2..9], 67]
[:count, [2..9], 3]
[:index, [2..9], 2, 4]
[:bit_set, [2..9], "\xFF\xA7\x01", true]
[:bit_clear, [2..9], "\x03\xA4\x01", true]
[:bit_flip, [2..9], "\xF3\xA6\x01", true]
[:get, [2...], 26947]
[:count, [2...], 7]
[:index, [2...], 2, 4]
[:bit_set, [2...], "\xFF\xFF\xFF", true]
[:bit_clear, [2...], "\x03\x00\x00", true]
[:bit_flip, [2...], "\xF3Z\xFE", true]
[:get, [..5], 15]
[:count, [..5], 4]
[:index, [..5], 0, 4]
[:bit_set, [..5], "?\xA5\x01", true]
[:bit_clear, [..5], "\x00\xA5\x01", true]
[:bit_flip, [..5], "0\xA5\x01", true]
IndexError: bit range -3.. out of string
IndexError: bit range -3.. out of string
IndexError: bit range -3.. out of string
IndexError: bit range -3.. out of string
IndexError: bit range -3.. out of string
IndexError: bit range -3.. out of string
[:get, [30..31], nil]
[:count, [30..31], 0]
[:index, [30..31], nil, nil]
IndexError: bit range 30..31 out of string
IndexError: bit range 30..31 out of string
IndexError: bit range 30..31 out of string
ArgumentError: negative bit length -1
ArgumentError: negative bit length -1
ArgumentError: negative bit length -1
ArgumentError: negative bit length -1
ArgumentError: negative bit length -1
ArgumentError: negative bit length -1
TypeError: no implicit conversion of true into Integer
"\r\xA5\x01"
"\x9F\x80\x01"
"\xBF\xA4\x01"
IndexError: bit offset 4 with length 1048576 out of string
"000011111010010100000001"
[:get, [0], 0]
ArgumentError: no bit length given
[:index, [0], 4, 0]
[:bit_set, [0], "\x8F\xA5\x01", true]
[:bit_clear, [0], "\x0F\xA5\x01", true]
[:bit_flip, [0], "\x8F\xA5\x01", true]
IndexError: bit offset -1 out of string
ArgumentError: no bit length given
IndexError: bit offset -1 out of string
IndexError: bit offset -1 out of string
IndexError: bit offset -1 out of string
IndexError: bit offset -1 out of string
[:get, [24], nil]
ArgumentError: no bit length given
[:index, [24], nil, nil]
IndexError: bit offset 24 out of string
IndexError: bit offset 24 out of string
IndexError: bit offset 24 out of string
IndexError: bit offset -25 out of string
ArgumentError: no bit length given
IndexError: bit offset -25 out of string
IndexError: bit offset -25 out of string
IndexError: bit offset -25 out of string
IndexError: bit offset -25 out of string
[:get, [3, 7], 62]
[:count, [3, 7], 5]
[:index, [3, 7], 4, 3]
[:bit_set, [3, 7], "\x1F\xE5\x01", true]
[:bit_clear, [3, 7], "\x00%\x01", true]
[:bit_flip, [3, 7], "\x10e\x01", true]
[:get, [20, 9], nil]
[:count, [20, 9], 1]
[:index, [20, 9], 23, 20]
IndexError: bit offset 20 with length 9 out of string
IndexError: bit offset 20 with length 9 out of string
IndexError: bit offset 20 with length 9 out of string
IndexError: bit offset -4 out of string
IndexError: bit offset -4 out of string
IndexError: bit offset -4 out of string
IndexError: bit offset -4 out of string
IndexError: bit offset -4 out of string
IndexError: bit offset -4 out of string
[:get, [0, 24], 1025281]
[:count, [0, 24], 9]
[:index, [0, 24], 4, 0]
[:bit_set, [0, 24], "\xFF\xFF\xFF", true]
[:bit_clear, [0, 24], "\x00\x00\x00", true]
[:bit_flip, [0, 24], "\xF0Z\xFE", true]
[:get, [0, 0], 0]
[:count, [0, 0], 0]
[:index, [0, 0], nil, nil]
[:bit_set, [0, 0], "\x0F\xA5\x01", true]
[:bit_clear, [0, 0], "\x0F\xA5\x01", true]
[:bit_flip, [0, 0], "\x0F\xA5\x01", true]
[:get, [24, 1], nil]
[:count, [24, 1], 0]
[:index, [24, 1], nil, nil]
IndexError: bit offset 24 with length 1 out of string
IndexError: bit offset 24 with length 1 out of string
IndexError: bit offset 24 with length 1 out of string
[:get, [2..9], 62]
[:count, [2..9], 5]
[:index, [2..9], 4, 2]
[:bit_set, [2..9], "?\xE5\x01", true]
[:bit_clear, [2..9], "\x00%\x01", true]
[:bit_flip, [2..9], "0e\x01", true]
[:get, [2...], 1025281]
[:count, [2...], 9]
[:index, [2...], 4, 2]
[:bit_set, [2...], "?\xFF\xFF", true]
[:bit_clear, [2...], "\x00\x00\x00", true]
[:bit_flip, [2...], "0Z\xFE", true]
[:get, [..5], 3]
[:count, [..5], 2]
[:index, [..5], 4, 0]
[:bit_set, [..5], "\xFF\xA5\x01", true]
[:bit_clear, [..5], "\x03\xA5\x01", true]
[:bit_flip, [..5], "\xF3\xA5\x01", true]
IndexError: bit range -3.. out of string
IndexError: bit range -3.. out of string
IndexError: bit range -3.. out of string
IndexError: bit range -3.. out of string
IndexError: bit range -3.. out of string
IndexError: bit range -3.. out of string
[:get, [30..31], nil]
[:count, [30..31], 0]
[:index, [30..31], nil, nil]
IndexError: bit range 30..31 out of string
IndexError: bit range 30..31 out of string
IndexError: bit range 30..31 out of string
ArgumentError: negative bit length -1
ArgumentError: negative bit length -1
ArgumentError: negative bit length -1
ArgumentError: negative bit length -1
ArgumentError: negative bit length -1
ArgumentError: negative bit length -1
TypeError: no implicit conversion of true into Integer
"\x0F\xA5\x01"
"\x00\x13\x01"
"\x02\xE5\x01"
IndexError: bit offset 4 with length 1048576 out of string
"111100001010010110000000"
[:get, [0], 1]
ArgumentError: no bit length given
[:index, [0], 0, 4]
[:bit_set, [0], "\x0F\xA5\x01", true]
[:bit_clear, [0], "\x0E\xA5\x01", true]
[:bit_flip, [0], "\x0E\xA5\x01", true]
IndexError: bit offset -1 out of string
ArgumentError: no bit length given
IndexError: bit offset -1 out of string
IndexError: bit offset -1 out of string
IndexError: bit offset -1 out of string
IndexError: bit offset -1 out of string
[:get, [24], nil]
ArgumentError: no bit length given
[:index, [24], nil, nil]
IndexError: bit offset 24 out of string
IndexError: bit offset 24 out of string
IndexError: bit offset 24 out of string
IndexError: bit offset -25 out of string
ArgumentError: no bit length given
IndexError: bit offset -25 out of string
IndexError: bit offset -25 out of string
IndexError: bit offset -25 out of string
IndexError: bit offset -25 out of string
[:get, [3, 7], 33]
[:count, [3, 7], 2]
[:index, [3, 7], 3, 4]
[:bit_set, [3, 7], "\xFF\xA7\x01", true]
[:bit_clear, [3, 7], "\a\xA4\x01", true]
[:bit_flip, [3, 7], "\xF7\xA6\x01", true]
[:get, [20, 9], nil]
[:count, [20, 9], 0]
[:index, [20, 9], nil, 20]
IndexError: bit offset 20 with length 9 out of string
IndexError: bit offset 20 with length 9 out of string
IndexError: bit offset 20 with length 9 out of string
IndexError: bit offset -4 out of string
IndexError: bit offset -4 out of string
IndexError: bit offset -4 out of string
IndexError: bit offset -4 out of string
IndexError: bit offset -4 out of string
IndexError: bit offset -4 out of string
[:get, [0, 24], 107791]
[:count, [0, 24], 9]
[:index, [0, 24], 0, 4]
[:bit_set, [0, 24], "\xFF\xFF\xFF", true]
[:bit_clear, [0, 24], "\x00\x00\x00", true]
[:bit_flip, [0, 24], "\xF0Z\xFE", true]
[:get, [0, 0], 0]
[:count, [0, 0], 0]
[:index, [0, 0], nil, nil]
[:bit_set, [0, 0], "\x0F\xA5\x01", true]
[:bit_clear, [0, 0], "\x0F\xA5\x01", true]
[:bit_flip, [0, 0], "\x0F\xA5\x01", true]
[:get, [24, 1], nil]
[:count, [24, 1], 0]
[:index, [24, 1], nil, nil]
IndexError: bit offset 24 with length 1 out of string
IndexError: bit offset 24 with length 1 out of string
IndexError: bit offset 24 with length 1 out of string
[:get, [2..9], 67]
[:count, [2..9], 3]
[:index, [2..9], 2, 4]
[:bit_set, [2..9], "\xFF\xA7\x01", true]
[:bit_clear, [2..9], "\x03\xA4\x01", true]
[:bit_flip, [2..9], "\xF3\xA6\x01", true]
[:get, [2...], 26947]
[:count, [2...], 7]
[:index, [2...], 2, 4]
[:bit_set, [2...], "\xFF\xFF\xFF", true]
[:bit_clear, [2...], "\x03\x00\x00", true]
[:bit_flip, [2...], "\xF3Z\xFE", true]
[:get, [..5], 15]
[:count, [..5], 4]
[:index, [..5], 0, 4]
[:bit_set, [..5], "?\xA5\x01", true]
[:bit_clear, [..5], "\x00\xA5\x01", true]
[:bit_flip, [..5], "0\xA5\x01", true]
IndexError: bit range -3.. out of string
IndexError: bit range -3.. out of string
IndexError: bit range -3.. out of string
IndexError: bit range -3.. out of string
IndexError: bit range -3.. out of string
IndexError: bit range -3.. out of string
[:get, [30..31], nil]
[:count, [30..31], 0]
[:index, [30..31], nil, nil]
IndexError: bit range 30..31 out of string
IndexError: bit range 30..31 out of string
IndexError: bit range 30..31 out of string
ArgumentError: negative bit length -1
ArgumentError: negative bit length -1
ArgumentError: negative bit length -1
ArgumentError: negative bit length -1
ArgumentError: negative bit length -1
ArgumentError: negative bit length -1
TypeError: no implicit conversion of true into Integer
"\r\xA5\x01"
"\x9F\x80\x01"
"\xBF\xA4\x01"
IndexError: bit offset 4 with length 1048576 out of string
9
TypeError: no implicit conversion of String into Integer
ArgumentError: expected 0 or 1 as bit: 2
FrozenError: can't modify frozen String: "\x0F\xA5\x01"
"\f0"
"?\xFC"
"3\xCC"
"\xF0\x0F"
ArgumentError: operands must have the same length (2 vs 1)
TypeError: no implicit conversion of Integer into String
#<Encoding:BINARY (ASCII-8BIT)>
[true, "a`"]
[true, "cf"]
[true, "\u0002\u0006"]
[true, "\x9E\x9D"]
