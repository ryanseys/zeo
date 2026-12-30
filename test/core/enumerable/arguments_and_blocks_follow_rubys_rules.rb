# Conversions, refusals and early exits across Enumerable.

def show(label)
  answer = begin
    yield.inspect
  rescue Exception => e
    "#{e.class}: #{e.message}"
  end
  puts "#{label}: #{answer.gsub(/0x\h+/, "0x")}"
end

show(:ifnone) { [1].find(-> { :none }) { false } }
show(:ifnone_refused) { [1].find(5) { false } }
show(:any_break) { [1, 2].any? { break 7 } }
show(:sum_break) { [1, 2].sum { break 7 } }
show(:sum_mixed) { [1, 2r, 0.1, 0.2, 0.3].sum }
show(:sum_infinite) { [1.0, Float::INFINITY, 3].sum }
show(:sum_nan) { [Float::INFINITY, -Float::INFINITY].sum }
show(:sum_compensated) { ([0.1] * 10).sum }
show(:zip_endless) { (1..3).zip(4..) }
show(:zip_refused) { (1..3).zip(5) }
show(:cycle) { seen = []; (1..3).cycle(2) { |x| seen << x }; seen }
show(:to_h_short) { (1..2).to_h { |x| [x] } }
show(:to_h_bare) { [1].to_h }
show(:to_h_range) { (1..2).to_h }
show(:to_h_hash) { { a: 1 }.to_h { 3 } }
show(:tally_bad) { [1, 1].each_entry.tally({ 1 => "a" }) }
show(:tally_frozen) { [1, 1].tally({}.freeze) }
show(:inject_name) { [1, 2].inject("+") }
show(:inject_bad) { [1, 2].inject(3, 4) }
show(:max_basic) { [BasicObject.new, BasicObject.new].max }
show(:sort_float) { [3, 1, 2].sort { Float::NAN } }
show(:sort_rational) { [3, 1, 2].sort { |a, b| Rational(a - b, 2) } }
__END__
ifnone: :none
ifnone_refused: NoMethodError: undefined method 'call' for an instance of Integer
any_break: 7
sum_break: 7
sum_mixed: 3.6
sum_infinite: Infinity
sum_nan: NaN
sum_compensated: 1.0
zip_endless: [[1, 4], [2, 5], [3, 6]]
zip_refused: TypeError: wrong argument type Integer (must respond to :each)
cycle: [1, 2, 3, 1, 2, 3]
to_h_short: ArgumentError: element has wrong array length (expected 2, was 1)
to_h_bare: TypeError: wrong element type Integer at 0 (expected array)
to_h_range: TypeError: wrong element type Integer (expected array)
to_h_hash: TypeError: wrong element type Integer (expected array)
tally_bad: TypeError: wrong argument type String (expected Integer)
tally_frozen: FrozenError: can't modify frozen Hash: {}
inject_name: 3
inject_bad: TypeError: 4 is not a symbol nor a string
max_basic: NoMethodError: undefined method '<=>' for an instance of BasicObject
sort_float: [3, 1, 2]
sort_rational: [1, 2, 3]
