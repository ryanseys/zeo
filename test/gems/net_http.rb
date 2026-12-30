# A request object from the locked net-http.
require "net/http"
p Net::HTTP::Get.new("/").method
__END__
"GET"
