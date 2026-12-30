# json 3's `JSON::ResumableParser` reads a document as it arrives.
require "json"
p JSON::ResumableParser.instance_methods(false).sort
__END__
[:<<, :clear, :empty?, :eos?, :parse, :parsed_bytes, :partial_value, :partial_value?, :rest, :value, :value?]
