# Edges of `step`, `pow`, `remainder` and `Integer#[]`.

def show(label)
  answer = begin
    yield.inspect
  rescue Exception => e
    "#{e.class}: #{e.message}"
  end
  puts "#{label}: #{answer.gsub(/0x\h+/, "0x")}"
end

show(:step_keywords) { 1.step(by: 2, to: 5).to_a }
show(:step_to_twice) { 1.step(5, to: 5) }
show(:step_by_twice) { 1.step(5, 1, by: 5) }
show(:step_zero) { 1.step(5, 0) { break } }
show(:step_unknown) { 1.step(5, foo: 1) }
show(:step_infinite) { 1.step(5.0, Float::INFINITY).to_a }
show(:step_infinite_down) { 1.0.step(by: -Float::INFINITY, to: -3).to_a }
show(:pow_mod_zero) { 2.pow(3, 0) }
show(:pow_mod_negative) { 2.pow(-3, 5) }
show(:pow_mod_float) { 2.pow(3, 1.5) }
show(:pow_huge) { 2**(2**40) }
show(:pow_rational) { [4**Rational(1, 2), 2**Rational(3)] }
show(:pow_zero) { 0**Rational(-1) }
show(:pow_complex) { (-8)**Rational(1, 3) }
show(:rational_pow) { [Rational(3, 4)**2, Rational(3, 4)**-2, Rational(1)**(2**80), Rational(-1)**(2**80 + 1)] }
show(:rational_pow_huge) { Rational(3, 4)**(2**80) }
show(:shift_zero) { [0 << 2**70, 0 >> -(2**70)] }
show(:bits) { [0b10100[1..1], 0b10100[1...1], 0b10100[2..4], 0b10100[4..1], -5[1..], (2**70)[3, 80]] }
show(:bits_beginless) { 0b10100[..1] }
show(:bits_beginless_set) { 0b10100[..3] }
show(:bits_width) { [5[-2, 4], 5[2, -1], 5[2, 0]] }
show(:remainder) { [5.5.remainder(-3.3), -5.0.remainder(Float::INFINITY), -(2**66).remainder(3.7)] }
show(:remainder_zero) { 5.0.remainder(0) }
show(:round) { [12345.round(-2**70), 12345.round(-2)] }
show(:to_r) { 3.to_r(1) }
show(:chr) { (2**70).chr }
__END__
step_keywords: [1, 3, 5]
step_to_twice: ArgumentError: to is given twice
step_by_twice: ArgumentError: step is given twice
step_zero: ArgumentError: step can't be 0
step_unknown: ArgumentError: unknown keyword: :foo
step_infinite: [1.0]
step_infinite_down: [1.0]
pow_mod_zero: ZeroDivisionError: divided by 0
pow_mod_negative: RangeError: Integer#pow() 1st argument cannot be negative when 2nd argument specified
pow_mod_float: TypeError: Integer#pow() 2nd argument not allowed unless all arguments are integers
pow_huge: ArgumentError: exponent is too large
pow_rational: [2.0, (8/1)]
pow_zero: ZeroDivisionError: divided by 0
pow_complex: (1.0000000000000002+1.7320508075688772i)
rational_pow: [(9/16), (16/9), (1/1), (-1/1)]
rational_pow_huge: ArgumentError: exponent is too large
shift_zero: [0, 0]
bits: [0, 0, 5, 1, -3, 147573952589676412928]
bits_beginless: 0
bits_beginless_set: ArgumentError: The beginless range for Integer#[] results in infinity
bits_width: [4, 1, 0]
remainder: [2.2, -5.0, -2.0135135135136837]
remainder_zero: ZeroDivisionError: divided by 0
round: RangeError: bignum too big to convert into 'long'
to_r: ArgumentError: wrong number of arguments (given 1, expected 0)
chr: RangeError: bignum out of char range
