# Values come back byte for byte, frozen, in the locale's encoding, and the
# pairs in the order the environment holds them.
ENV.replace({})
ENV["Z"] = "last letter"
ENV["A"] = "\xff\xfe".b
ENV["M"] = "é"

p ENV.keys
p ENV["A"].bytes, ENV["A"].valid_encoding?
p ENV["M"], ENV["M"].encoding, ENV["M"].frozen?
p ENV.key("é"), ENV.key?("M"), ENV.rassoc("last letter"), ENV.value?(3)

p ENV.reject! { |k, _| k == "A" }.equal?(ENV)
p ENV.select!.size, ENV.delete_if.class
p ENV.keep_if { true }.equal?(ENV), ENV.reject! { false }
p ENV.respond_to?(:each_pair), ENV.method(:key?).call("Z")
__END__
["Z", "A", "M"]
[255, 254]
false
"é"
#<Encoding:UTF-8>
true
"M"
true
["Z", "last letter"]
nil
true
2
Enumerator
true
nil
true
true
