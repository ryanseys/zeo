# A route with a parameter.
ENV["APP_ENV"] = "test"
require "sinatra/base"
require "rack/mock"
class App < Sinatra::Base
  get("/h/:n") { "hi #{params[:n]}" }
end
p Rack::MockRequest.new(App).get("/h/bob").body
__END__
"hi bob"
