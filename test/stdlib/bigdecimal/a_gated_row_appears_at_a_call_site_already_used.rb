# `Kernel#BigDecimal` exists only from `require "bigdecimal"` on, and every
# class inherits Kernel. Flattening a chain for the call-site caches has to
# leave that one name to the live walk: the sites below run before the require,
# where the name is missing, and again after it, where it is not.

def convert(receiver)
  receiver.__send__(:BigDecimal, "1.5")
rescue NoMethodError => e
  "#{e.class}: #{e.name}"
end

def implicit
  BigDecimal("2.5").to_s
rescue NoMethodError => e
  "#{e.class}: #{e.name}"
end

receivers = ["a string", 7, [1], { a: 1 }, 1..2]

# Ordinary methods of the same receivers, so each class's rows are flattened
# before the require.
p receivers.map { |r| r.hash == r.hash }
p "abc".getbyte(1), 7.succ, [3, 1].sort

sites = -> { [*receivers.map { |r| convert(r).to_s }, implicit] }
puts sites.call
require "bigdecimal"
puts sites.call

# A user method of the same name on a more-derived class still wins.
class String
  def BigDecimal(text) = "mine: #{text}"
end
puts convert("a string")
puts convert(7).to_s
__END__
[true, true, true, true, true]
98
8
[1, 3]
NoMethodError: BigDecimal
NoMethodError: BigDecimal
NoMethodError: BigDecimal
NoMethodError: BigDecimal
NoMethodError: BigDecimal
NoMethodError: BigDecimal
0.15e1
0.15e1
0.15e1
0.15e1
0.15e1
0.25e1
mine: 1.5
0.15e1
