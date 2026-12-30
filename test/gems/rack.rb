# A query string, and a request to a lambda.
require "rack"
p Rack::Utils.parse_nested_query("a[b]=1")
p Rack::MockRequest.new(->(_env) { [200, {}, ["hi"]] }).get("/").body
__END__
{"a" => {"b" => "1"}}
"hi"
