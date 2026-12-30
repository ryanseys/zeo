# Kernel#Integer tries to_int, to_str and to_i in that order, and says what
# the last one answered when that is no Integer.
def try
  p yield
rescue => e
  puts "#{e.class}: #{e.message}"
end

class Both; def to_int() = nil; def to_i() = nil; end
class Text; def to_i() = "1"; end
class LyingInt; def to_int() = "1"; end
class SecondChance; def to_int() = nil; def to_i() = 3; end
class Raising; def to_int() = raise("no"); def to_i() = 4; end
class Stringy; def to_str() = "0x1f"; def to_i() = raise("not asked"); end
class BadStringy; def to_str() = 1; end

[Both, Text, LyingInt, SecondChance, Raising, Stringy, BadStringy, Object].each do |c|
  try { Integer(c.new) }
end
try { Integer(nil) }
try { Integer([1]) }

class BadIO; def to_io() = 1; end
try { IO.try_convert(BadIO.new) }
try { system("true", out: BadIO.new) }
__END__
TypeError: can't convert Both into Integer (Both#to_i gives nil)
TypeError: can't convert Text into Integer (Text#to_i gives String)
TypeError: can't convert LyingInt into Integer
3
4
31
TypeError: can't convert BadStringy into String (BadStringy#to_str gives Integer)
TypeError: can't convert Object into Integer
TypeError: can't convert nil into Integer
TypeError: can't convert Array into Integer
TypeError: can't convert BadIO into IO (BadIO#to_io gives Integer)
TypeError: can't convert BadIO into IO (BadIO#to_io gives Integer)
