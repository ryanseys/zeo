# What `#{}` puts in a string: an object's own `to_s`, as the String it is.
def shape(s) = s.gsub(/0x\h+/, "0xXX")

class NotAString; def to_s = 42; end
class NilToS; def to_s = nil; end
puts shape("a#{NotAString.new}b"), shape("#{NilToS.new}")
class Plain; end
puts shape("#{Plain.new}")

# A singleton `to_s`.
o = Object.new
def o.to_s = "mine"
puts "<#{o}>"
s = +"str"
def s.to_s = "not asked"
puts "<#{s}>"

# A String subclass is a String already.
class Sub < String; def to_s = "not asked either"; end
puts "<#{Sub.new("own")}>"

# A class's.
class K; def self.to_s = "K itself"; end
puts "#{K} #{Plain} #{Comparable}"
class BadK; def self.to_s = 1; end
puts shape("#{BadK}")

# The encoding and bytes of the answer are kept.
class Latin; def to_s = "\xE9".dup.force_encoding("ISO-8859-1"); end
x = "#{Latin.new}"
p x.encoding, x.bytes
begin
  "\u00e9#{Latin.new}"
rescue => e
  p e.class
end
class Bin; def to_s = "\xFF".b; end
p "#{Bin.new}".encoding

# A builtin whose class was given another.
class Integer; alias plain to_s; def to_s(*) = "i" + plain; end
puts "#{5} #{[5]}"

# Private, missing, and one that raises.
class Priv; private def to_s = "private"; end
puts "#{Priv.new}"
class Missing < BasicObject; def method_missing(n, *a) = "missing #{n}"; end
puts "#{Missing.new}"
begin
  "#{BasicObject.new}"
rescue NoMethodError => e
  puts e.message
end
class Boom; def to_s = raise("boom"); end
begin
  "#{Boom.new}"
rescue => e
  puts e.message
end
class Integer; def to_s(...) = plain(...); end
p "#{nil}#{true}#{1.5}#{:sym.inspect}#{1..2}#{[1, nil]}#{{a: 1}}"
class Symbol; def to_s = 7; end
puts shape("#{:a}")
__END__
a#<NotAString:0xXX>b
#<NilToS:0xXX>
#<Plain:0xXX>
<mine>
<str>
<own>
K itself Plain Comparable
#<Class:0xXX>
#<Encoding:ISO-8859-1>
[233]
Encoding::CompatibilityError
#<Encoding:BINARY (ASCII-8BIT)>
i5 [5]
private
missing to_s
undefined method 'to_s' for an instance of BasicObject
boom
"true1.5:sym1..2[1, nil]{a: 1}"
#<Symbol:0xXX>
