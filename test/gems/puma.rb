# Loading the server, C parser included.
require "puma"
require "puma/server"
p Puma::Server.name
__END__
"Puma::Server"
