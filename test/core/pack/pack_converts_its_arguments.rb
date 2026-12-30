# Integers go through `to_int`, strings through `to_str`, floats only from a
# Numeric, and `M` takes anything through `to_s`.
class Duck
  def initialize(v) = (@v = v)
  def to_int = @v
  def to_str = @v
  def to_s = "duck"
end

class Two < Numeric
  def to_f = 2.0
end

def try
  p yield
rescue StandardError => e
  puts "#{e.class}: #{e.message}"
end

try { [Duck.new(65), Duck.new(2**64 + 66)].pack("CC") }
try { [Duck.new("abc")].pack("a2") }
try { [Duck.new("abc")].pack("m0") }
try { [Duck.new("abc"), :sym, nil].pack("M*M*M*") }
try { [Two.new, 3r, 2**70].pack("e*") }
try { ["1.5"].pack("e") }
try { [nil].pack("e") }
try { [nil].pack("C") }
try { [nil].pack("m") }
try { [nil, nil].pack("a2A2") }
try { [].pack("C") }
try { [-1].pack("w") }
try { [2**70].pack("w") }
try { [-1].pack("U") }
try { [0x7fffffff, 0xd800].pack("U*").bytes }
try { [2**64].pack("U") }
try { [1e39, -1e39, 0.0 / 0.0].pack("g*") }
__END__
"AB"
"ab"
"YWJj"
"duck=\nsym=\n"
"\x00\x00\x00@\x00\x00@@\x00\x00\x80b"
TypeError: can't convert String into Float
TypeError: can't convert nil into Float
TypeError: no implicit conversion of nil into Integer
TypeError: no implicit conversion of nil into String
"\x00\x00  "
ArgumentError: too few arguments
ArgumentError: can't compress negative numbers
"\x81\x80\x80\x80\x80\x80\x80\x80\x80\x80\x00"
RangeError: pack(U): value out of range
[253, 191, 191, 191, 191, 191, 237, 160, 128]
RangeError: bignum too big to convert into 'long'
"\x7F\x80\x00\x00\xFF\x80\x00\x00\x7F\xC0\x00\x00"
