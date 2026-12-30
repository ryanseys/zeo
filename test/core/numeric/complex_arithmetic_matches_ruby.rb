# Powers along an axis or a diagonal are exact, division scales by the larger
# part, and a zero part absorbs an infinity.

def show(label)
  answer = begin
    yield.inspect
  rescue Exception => e
    "#{e.class}: #{e.message}"
  end
  puts "#{label}: #{answer.gsub(/0x\h+/, "0x")}"
end

show(:pow) { [Complex(1, 2)**3, Complex(1, 2)**-3, Complex(1, 1)**5, Complex(1, -1)**-3, Complex(0, 2)**4] }
show(:pow_polar) { [Complex(1.5, 2)**2.5, Complex(3, 4)**Rational(1, 2), 2**Complex(1, 2)] }
show(:pow_exact) { [Complex(1, 2)**Complex(3, 0), 2**Complex(3, 0), Complex(3, 4)**0, Complex(3, 4)**0.0] }
show(:pow_rational) { Complex(Rational(1, 2), Rational(1, 3))**3 }
show(:pow_zero) { Complex(0, 0)**-1 }
show(:divide) { [Complex(1, 2) / Complex(3, 4), Complex(1.0, 2) / Complex(3, 4), Complex(1, 2).quo(2)] }
show(:divide_zero) { Complex(1, 2) / 0 }
show(:divide_float_zero) { Complex(1, 2) / 0.0 }
show(:fdiv) { Complex(1, 2).fdiv(3) }
show(:fdiv_nil) { Complex(1, 2).fdiv(nil) }
show(:times_infinity) { Complex(1, 2) * Complex(Float::INFINITY, 0) }
show(:plus_word) { Complex(1, 2) + "a" }
show(:coerce_word) { Complex(1, 2).coerce("a") }
show(:compare) { [Complex(1, 2) == "a", Complex(1, 2) <=> "a", Complex(1, 0) <=> 2] }
show(:eql) { [Complex(1, 2).eql?(Complex(1.0, 2)), Complex(1, 2).eql?(Complex(1, 2))] }
show(:to_r) { Complex(1, 0.0).to_r }
show(:to_i) { Complex(1, 0.0).to_i }
show(:polar) { [Complex.polar(3, 2.0), Complex.polar(1, Complex(2, 0))] }
show(:infinite) { [Complex(Float::NAN, 0).infinite?, Complex(1, -Float::INFINITY).infinite?] }
__END__
pow: [(-11-2i), ((-11/125)+(2/125)*i), (-4-4i), ((-1/4)+(1/4)*i), (16+0i)]
pow_polar: [(-6.7175144212722+7.247844507162115i), (2.0+1.0i), (0.36691394948660344+1.9660554808224875i)]
pow_exact: [(-11-2i), (8+0i), (1+0i), (1.0+0.0i)]
pow_rational: ((-1/24)+(23/108)*i)
pow_zero: ZeroDivisionError: divided by 0
divide: [((11/25)+(2/25)*i), (0.44+0.08i), ((1/2)+1i)]
divide_zero: ZeroDivisionError: divided by 0
divide_float_zero: (Infinity+Infinity*i)
fdiv: (0.3333333333333333+0.6666666666666666i)
fdiv_nil: TypeError: nil can't be coerced into Complex
times_infinity: (Infinity+Infinity*i)
plus_word: TypeError: String can't be coerced into Complex
coerce_word: TypeError: String can't be coerced into Complex
compare: [false, nil, -1]
eql: [false, true]
to_r: (1/1)
to_i: RangeError: can't convert 1+0.0i into Integer
polar: [(-1.2484405096414273+2.727892280477045i), (-0.4161468365471424+0.9092974268256817i)]
infinite: [nil, 1]
