# Building a Struct or a Data and reaching its members.

def show(label)
  answer = begin
    yield.inspect
  rescue Exception => e
    "#{e.class}: #{e.message}"
  end
  puts "#{label}: #{answer.gsub(/0x\h+/, "0x")}"
end

S = Struct.new(:a, :b)
show(:recursive_equal) { a = S.new(1); a.b = a; b = S.new(1); b.b = b; [a == b, a.eql?(b)].tap { a.b = b.b = nil } }
show(:equal) { [S.new(1, 2) == S.new(1.0, 2), S.new(1, 2).eql?(S.new(1.0, 2))] }
show(:deconstruct_keys) { S.new(1, 2).deconstruct_keys([:a, :c]) }
show(:deconstruct_keys_bad) { S.new(1, 2).deconstruct_keys(1) }
show(:to_h_block) { S.new(1, 2).to_h { |k, v| [v, k] } }
show(:to_h_bad) { S.new(1, 2).to_h { |k, v| v } }
show(:values_past) { S.new(1, 2).values_at(5) }
show(:values_range) { S.new(1, 2).values_at(0..5) }
show(:values_before) { S.new(1, 2).values_at(-3) }
show(:index_past) { S.new(1, 2)[2] }
show(:index_name) { S.new(1, 2)[:z] }
show(:nameless) { Struct.new(nil, :x).new(1).x }
show(:hash_member) { Struct.new(:x, { y: 1 }) }
show(:unknown_keyword) { Struct.new(:x, y: 1) }
show(:small_name) { Struct.new("foo") }
named = Object.new
def named.to_str = "Named"
show(:named) { Struct.new(named, :x) }
show(:block_argument) { given = nil; made = Struct.new(:x) { |k| given = k }; made.equal?(given) }

D = Data.define(:x, :y)
show(:data_short) { D.new(1) }
show(:data_long) { D.new(1, 2, 3) }
show(:data_unknown) { D.new(x: 1, y: 2, z: 3) }
show(:data_strings) { D.new("x" => 1, "y" => 2) }
show(:data_position) { D.new(1 => 2) }
show(:data_with) { [D.new(1, 2).with(y: 5), D.new(1, 2).with] }
show(:data_with_bad) { D.new(1, 2).with(5) }
show(:data_equal) { [D.new(1, 2) == D.new(1.0, 2), D.new(1, 2).eql?(D.new(1.0, 2)), D.new(1, 2).hash == D.new(1, 2).hash] }
show(:data_keys) { D.new(1, 2).deconstruct_keys(["x", :y]) }
show(:data_keys_position) { D.new(1, 2).deconstruct_keys([0]) }
show(:data_setter) { Data.define(:x=) }
show(:data_twice) { Data.define(:x, :x) }
class Short < S; def initialize(a) = super(a, 9); end
show(:short) { Short.new(4) }
class Defaulted < D; def initialize(x:, y: 0) = super; end
show(:defaulted) { [Defaulted.new(4), Defaulted.new(x: 3), Defaulted.new(3).with(y: 4)] }
__END__
recursive_equal: [true, true]
equal: [true, false]
deconstruct_keys: {a: 1}
deconstruct_keys_bad: TypeError: wrong argument type Integer (expected Array or nil)
to_h_block: {1 => :a, 2 => :b}
to_h_bad: TypeError: wrong element type Integer (expected array)
values_past: IndexError: offset 5 too large for struct(size:2)
values_range: [1, 2, nil, nil, nil, nil]
values_before: IndexError: offset -3 too small for struct(size:2)
index_past: IndexError: offset 2 too large for struct(size:2)
index_name: NameError: no member 'z' in struct
nameless: 1
hash_member: TypeError: {y: 1} is not a symbol nor a string
unknown_keyword: ArgumentError: unknown keyword: :y
small_name: NameError: identifier foo needs to be constant
named: Struct::Named
block_argument: true
data_short: ArgumentError: missing keyword: :y
data_long: ArgumentError: wrong number of arguments (given 3, expected 0..2)
data_unknown: ArgumentError: unknown keyword: :z
data_strings: #<data D x=1, y=2>
data_position: TypeError: 1 is not a symbol nor a string
data_with: [#<data D x=1, y=5>, #<data D x=1, y=2>]
data_with_bad: ArgumentError: wrong number of arguments (given 1, expected 0)
data_equal: [true, false, true]
data_keys: {"x" => 1, y: 2}
data_keys_position: TypeError: 0 is not a symbol nor a string
data_setter: ArgumentError: invalid data member: x=
data_twice: ArgumentError: duplicate member: x
short: #<struct Short a=4, b=9>
defaulted: [#<data Defaulted x=4, y=0>, #<data Defaulted x=3, y=0>, #<data Defaulted x=3, y=4>]
