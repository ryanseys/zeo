# Math converts through `Float`'s own rules and keeps its digits past the
# range of a double.

def show(label)
  answer = begin
    yield.inspect
  rescue Exception => e
    "#{e.class}: #{e.message}"
  end
  puts "#{label}: #{answer.gsub(/0x\h+/, "0x")}"
end

show(:log_huge) { [Math.log(2**5000), Math.log2(2**5000), Math.log10(10**400)] }
show(:log_base) { [Math.log(8, 2), Math.log(2**3000, 2**1000)] }
show(:log_negative) { Math.log(-1) }
show(:log_word) { Math.log("1") }
show(:log_nil) { Math.log(nil) }
show(:log_zero) { [Math.log(0), Math.log2(0.0)] }
show(:sqrt_negative) { Math.sqrt(-1) }
show(:acos) { Math.acos(1.1) }
show(:atanh) { [Math.atanh(1), Math.atanh(-1)] }
show(:atanh_outside) { Math.atanh(2) }
show(:acosh) { Math.acosh(0) }
show(:cbrt) { [Math.cbrt(27), Math.cbrt(-8), Math.cbrt(1e300)] }
show(:gamma) { [Math.gamma(5), Math.gamma(171), Math.gamma(172)] }
show(:gamma_negative) { Math.gamma(-1) }
show(:lgamma) { [Math.lgamma(0), Math.lgamma(-0.5)] }
show(:ldexp) { [Math.ldexp(0.5, 3), Math.ldexp(1.5, 2.9)] }
show(:ldexp_word) { Math.ldexp(1, "a") }
show(:frexp) { Math.frexp(1234) }
__END__
log_huge: [3465.7359027997263, 5000.0, 400.0]
log_base: [3.0, 3.0]
log_negative: Math::DomainError: Numerical argument is out of domain - log
log_word: TypeError: can't convert String into Float
log_nil: TypeError: can't convert nil into Float
log_zero: [-Infinity, -Infinity]
sqrt_negative: Math::DomainError: Numerical argument is out of domain - sqrt
acos: Math::DomainError: Numerical argument is out of domain - acos
atanh: [Infinity, -Infinity]
atanh_outside: Math::DomainError: Numerical argument is out of domain - atanh
acosh: Math::DomainError: Numerical argument is out of domain - acosh
cbrt: [3.0, -2.0, 1.0e+100]
gamma: [24.0, 7.257415615307999e+306, Infinity]
gamma_negative: Math::DomainError: Numerical argument is out of domain - gamma
lgamma: [[Infinity, 1], [1.2655121234846454, -1]]
ldexp: [4.0, 6.0]
ldexp_word: TypeError: no implicit conversion of String into Integer
frexp: [0.6025390625, 11]
