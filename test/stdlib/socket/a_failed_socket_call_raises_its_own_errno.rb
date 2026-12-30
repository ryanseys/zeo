# A failed socket(2) raises the class its errno names, whichever errno it is.
# An unmapped one used to surface as a bare SystemCallError.
require "socket"

begin
  Socket.new(:INET, :STREAM, 255)
rescue SystemCallError => e
  p e.class
end
__END__
Errno::EPROTONOSUPPORT
