# A client class with a base URI.
require "httparty"
class Client
  include HTTParty
  base_uri "x.y"
end
p Client.base_uri
__END__
"http://x.y"
