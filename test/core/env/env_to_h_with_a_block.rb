# ENV.to_h with a block names the bad pair without an index, unlike Hash#to_h.
ENV.replace("A" => "1", "B" => "2")

p ENV.values_at("B", "A", "C")
p ENV.to_h { |k, v| [k.to_sym, v.to_i] }

[[1], [1, 2, 3], "text"].each do |answer|
  ENV.to_h { answer }
rescue ArgumentError, TypeError => e
  puts "#{e.class}: #{e.message}"
end

pair = Object.new
def pair.to_ary = [:from, :to_ary]
p ENV.to_h { pair }
__END__
["2", "1", nil]
{A: 1, B: 2}
ArgumentError: element has wrong array length (expected 2, was 1)
ArgumentError: element has wrong array length (expected 2, was 3)
TypeError: wrong element type String (expected array)
{from: :to_ary}
