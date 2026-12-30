# ENV.fetch_values, new in Ruby 4.1: values_at that refuses a missing name.
ENV.replace("A" => "1", "B" => "2")

p ENV.fetch_values
p ENV.fetch_values("B", "A")
p ENV.fetch_values("B", "nope") { |name| "no #{name}" }
begin
  ENV.fetch_values("A", "nope", "other")
rescue KeyError => e
  p e.message, e.key, e.receiver.equal?(ENV)
end
begin
  ENV.fetch_values(:A)
rescue TypeError => e
  puts e.message
end
__END__
[]
["2", "1"]
["2", "no nope"]
"key not found: \"nope\""
"nope"
true
no implicit conversion of Symbol into String
