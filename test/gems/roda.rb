# A routing tree.
require "roda"
require "rack/mock"
class App < Roda
  route { |r| r.root { "hi" } }
end
p Rack::MockRequest.new(App.app).get("/").body
__END__
"hi"
