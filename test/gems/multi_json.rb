# The adapter it picks for itself.
require "multi_json"
p MultiJson.load('{"a":1}')
__END__
{"a" => 1}
