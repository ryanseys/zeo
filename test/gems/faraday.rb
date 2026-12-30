# A request through the test adapter.
require "faraday"
conn = Faraday.new { |f| f.adapter(:test) { |s| s.get("/x") { [200, {}, "ok"] } } }
p conn.get("/x").body
__END__
"ok"
