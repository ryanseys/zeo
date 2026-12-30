# A library only an `eval` asks for has its name and its Ruby half, and none of
# it shows before then.
p defined?(Zlib), defined?(JSON)
eval 'require "zlib"; p Zlib.crc32("a")'
p Zlib.name, Zlib::Deflate.name, Zlib::Error.ancestors.take(3)

eval <<~RUBY
  require "json"
  p JSON::VERSION.class, JSON.parse("[1]")
RUBY
p JSON.name, JSON::ParserError.superclass
p defined?(Digest)
__END__
nil
nil
3904355907
"Zlib"
"Zlib::Deflate"
[Zlib::Error, StandardError, Exception]
String
[1]
"JSON"
JSON::JSONError
nil
